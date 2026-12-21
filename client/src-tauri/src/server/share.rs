//! A single visible desktop session. A host-approved controller may use its
//! device signature instead of the two interactive decisions.
use super::ServerCtx;
use lingkong_core::state::TakeoverMode;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tauri::{Manager, WebviewWindow};
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

pub const FRAME_AGE: Duration = Duration::from_millis(1800);
pub(super) const LEASE: Duration = Duration::from_secs(6);
pub(super) const MCP_LEASE: Duration = Duration::from_secs(60);
const DECISION: Duration = Duration::from_secs(35);
pub const NOTICE: &str = "share-notice";
pub const NOTICE_WIDTH: f64 = 312.0;
pub const NOTICE_HEIGHT: f64 = 102.0;
const STRIP_HEIGHT: f64 = 48.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Pending,
    Watching,
    Requesting,
    Manual,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub monitor: usize,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

impl Screen {
    pub fn point(&self, x: Option<f64>, y: Option<f64>) -> Result<(i32, i32), &'static str> {
        let (Some(x), Some(y)) = (x, y) else {
            return Err("缺少画面坐标");
        };
        if !(0.0..=1.0).contains(&x)
            || !(0.0..=1.0).contains(&y)
            || self.width == 0
            || self.height == 0
        {
            return Err("坐标超出共享画面");
        }
        Ok((
            self.left + ((self.width - 1) as f64 * x).round() as i32,
            self.top + ((self.height - 1) as f64 * y).round() as i32,
        ))
    }
}

pub struct Session {
    pub id: Uuid,
    pub(super) pipe: Option<super::v3::Offer>,
    pub caller: String,
    pub phase: Phase,
    pub readonly: bool,
    pub trusted: bool,
    // A signed MCP session can outlive a preview. A short-lived ticket is
    // explicitly refreshed by the controller, never by input or a timer.
    pub(super) background: bool,
    ticket: Option<Instant>,
    pub revision: u64,
    pub ai_key: Uuid,
    pub needs_screenshot: bool,
    pub local_pause: bool,
    pub updated: Instant,
    pub changed: Instant,
    pub decision: Uuid,
    pub frame: u64,
    pub frames: std::collections::VecDeque<(u64, Instant, Screen)>,
    pub last_sequence: u64,
    pub activity: &'static str,
}

impl Session {
    pub fn new(id: Uuid, caller: String, readonly: bool) -> Self {
        let now = Instant::now();
        Self {
            id,
            pipe: None,
            caller,
            readonly,
            phase: Phase::Pending,
            trusted: false,
            background: false,
            ticket: None,
            revision: 1,
            ai_key: Uuid::new_v4(),
            local_pause: false,
            needs_screenshot: false,
            updated: now,
            changed: now,
            decision: Uuid::new_v4(),
            frame: 0,
            frames: Default::default(),
            last_sequence: 0,
            activity: "等待被控端同意",
        }
    }
    pub(super) fn start_trusted(&mut self) {
        self.trusted = true;
        self.transition(
            Phase::Watching,
            if self.readonly {
                "已验证主控 · 仅观屏"
            } else {
                "已验证主控 · AI 可操作"
            },
        );
    }
    pub(super) fn refresh_mcp(&mut self, caller: &str) -> Result<(), &'static str> {
        if !self.background || !self.trusted || self.caller != caller || self.readonly {
            return Err("未获准使用后台 MCP");
        }
        if self.phase == Phase::Watching && !self.local_pause {
            self.updated = Instant::now();
            self.ticket = Some(self.updated);
        }
        Ok(())
    }

    pub fn expired(&self, now: Instant) -> bool {
        let lease = if self.background { MCP_LEASE } else { LEASE };
        now.saturating_duration_since(self.updated) > lease
            || (self.phase == Phase::Pending
                && now.saturating_duration_since(self.changed) > DECISION)
    }
    pub fn transition(&mut self, to: Phase, action: &'static str) {
        self.phase = to;
        self.revision += 1;
        self.changed = Instant::now();
        self.decision = Uuid::new_v4();
        self.ai_key = Uuid::new_v4();
        self.activity = action;
        self.ticket = None;
        self.frames.clear();
        self.last_sequence = 0;
    }
    pub fn update(&mut self, now: Instant, readonly: bool) {
        if readonly && !self.readonly {
            self.readonly = true;
            if self.phase != Phase::Pending {
                self.transition(Phase::Watching, "被控端已切换为仅观屏");
            }
        }
        if self.phase == Phase::Requesting && now.saturating_duration_since(self.changed) > DECISION
        {
            self.transition(Phase::Paused, "接管申请已超时，AI 保持暂停");
        }
        if (self.phase == Phase::Manual
            || (self.phase == Phase::Watching
                && !self.background
                && !self.readonly
                && !self.frames.is_empty()))
            && now
                .saturating_duration_since(self.frames.back().map(|f| f.1).unwrap_or(self.changed))
                > FRAME_AGE
        {
            self.transition(Phase::Paused, "画面过期，已释放控制");
        }
    }
    pub fn response(&self) -> Value {
        let mut reply = json!({"ok":true,"phase":self.phase,"trusted":self.trusted,"readOnly":self.readonly,"localPause":self.local_pause,"revision":self.revision,
            "activity":self.activity,"code":self.id.simple().to_string()[..6].to_uppercase()});
        // The viewer daemon removes this ephemeral AI grant before forwarding to its UI.
        if self.phase == Phase::Watching && !self.readonly && self.fresh() {
            reply["ai_key"] = json!(self.ai_key)
        }
        reply
    }
    pub fn on_frame(&mut self, screen: Screen, taken: Instant) -> u64 {
        if self.frames.back().is_some_and(|f| f.2 != screen) {
            self.frames.clear();
        }
        self.frame += 1;
        self.frames.push_back((self.frame, taken, screen));
        while self.frames.len() > 64 {
            self.frames.pop_front();
        }
        self.frame
    }
    pub fn allowed_frame(&self, frame: u64, monitor: usize) -> Result<Screen, &'static str> {
        self.frames
            .iter()
            .find(|f| f.0 == frame && f.1.elapsed() < FRAME_AGE && f.2.monitor == monitor)
            .map(|f| f.2)
            .ok_or("画面已过期，请等待新画面")
    }
    pub fn viewer_action(
        &mut self,
        action: &str,
        rev: u64,
        frame: u64,
        monitor: usize,
    ) -> Result<(), &'static str> {
        use Phase::*;
        if self.local_pause {
            return Err("请先由被控端恢复共享");
        }
        if self.phase == Pending || self.revision != rev {
            return Err("控制状态已改变，请等待刷新");
        }
        match (action, self.phase) {
            ("take", Watching | Paused) if !self.readonly => {
                self.allowed_frame(frame, monitor)?;
                if self.trusted {
                    self.transition(Manual, "人工独占 · AI 已暂停");
                } else {
                    self.transition(Requesting, "AI 已暂停，等待被控端允许接管");
                }
            }
            ("pause", Watching) if !self.readonly => self.transition(Paused, "AI 已暂停"),
            ("release", Manual | Requesting) => self.transition(Paused, "已释放控制，AI 保持暂停"),
            ("resume", Paused | Manual) if !self.readonly => {
                self.allowed_frame(frame, monitor)?;
                self.needs_screenshot = true;
                self.transition(Watching, "已交还 AI，等待重新截图");
            }
            _ => return Err("当前权限不允许这个操作"),
        }
        Ok(())
    }
    pub fn local_action(&mut self, decision: Uuid, action: &str) -> Result<(), &'static str> {
        use Phase::*;
        if decision != self.decision {
            return Err("申请已失效");
        }
        match (self.phase, action) {
            (Pending, "observe") => {
                self.readonly = true;
                self.transition(Watching, "被控端仅允许观屏")
            }
            (Pending, "allow") if !self.readonly => {
                self.transition(Watching, "已同意共享和 AI 操作")
            }
            (Requesting, "allow") if !self.readonly => {
                self.transition(Manual, "人工独占 · AI 已暂停")
            }
            (Requesting, "decline") => self.transition(Paused, "被控端拒绝接管，AI 保持暂停"),
            (Manual | Watching, "pause") if !self.readonly => {
                self.local_pause = true;
                self.transition(Paused, "被控端已暂停，等待本机恢复");
            }
            (Paused, "resume") if self.local_pause => {
                self.local_pause = false;
                self.needs_screenshot = true;
                self.transition(Watching, "本机已恢复 AI，请重新截图");
            }
            _ => return Err("操作已失效"),
        }
        Ok(())
    }
    fn fresh(&self) -> bool {
        (self.background && self.trusted && self.ticket.is_some_and(|t| t.elapsed() < FRAME_AGE))
            || self
                .frames
                .back()
                .is_some_and(|f| f.1.elapsed() < FRAME_AGE)
    }
    pub fn allow_ai(
        &self,
        key: Option<&str>,
        name: &str,
        args: &Value,
    ) -> Result<(), &'static str> {
        if self.expired(Instant::now()) || self.phase == Phase::Pending {
            return Err("需要被控端先同意共享");
        }
        if self.phase != Phase::Watching {
            return Err("人工接管或 AI 已暂停，请等待交还后重新截图");
        }
        if !self.fresh() {
            return Err("请等待主控端收到最新画面");
        }
        if key.and_then(|s| Uuid::parse_str(s).ok()) != Some(self.ai_key) {
            return Err("此会话已过期，请在主控端重新确认共享");
        }
        let action = args["action"].as_str().unwrap_or("");
        let view = matches!(
            (name, action),
            ("cua_screenshot", _)
                | ("cua_window_manage", "list")
                | ("cua_session_control", "status")
        );
        if self.readonly {
            return Err("被控端仅允许观屏");
        }
        if !view && self.needs_screenshot {
            return Err("交还后请先重新截图，再根据新画面继续操作");
        }
        if matches!(name, "cua_privacy_shield" | "cua_flight_log")
            || (name == "cua_session_control" && action == "show_console")
        {
            return Err("隐私规则、历史记录和本机控制台仅供本机使用");
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Host {
    pub(super) approval: super::controller::Approval,
    pub session: Mutex<Option<Session>>,
    // The next AI request must not undo a user's stop or an expired pause.
    pub(super) suspended: std::sync::atomic::AtomicBool,
    // Do not queue old actions across a hand-off. A control request waits
    // for the current operation, while new inputs use try_lock.
    pub operation: std::sync::Arc<AsyncMutex<()>>,
    pub capture: std::sync::Arc<AsyncMutex<()>>,
}

pub fn end(ctx: &ServerCtx, reason: &str) {
    suspend_if(ctx, reason, |_| true);
}

pub fn end_if(ctx: &ServerCtx, reason: &str, matches: impl FnOnce(&Session) -> bool) {
    finish(ctx, reason, matches, false)
}
pub(super) fn suspend_if(ctx: &ServerCtx, reason: &str, matches: impl FnOnce(&Session) -> bool) {
    finish(ctx, reason, matches, true)
}
fn finish(ctx: &ServerCtx, reason: &str, matches: impl FnOnce(&Session) -> bool, stop: bool) {
    {
        let mut slot = ctx.host.session.lock();
        if !slot.as_ref().is_some_and(matches) {
            return;
        }
        let s = slot.as_ref().unwrap();
        if s.trusted
            && (stop || matches!(s.phase, Phase::Manual | Phase::Paused | Phase::Requesting))
        {
            ctx.host
                .suspended
                .store(true, std::sync::atomic::Ordering::Release);
        }
        *slot = None;
        ctx.state.set_remote_share_active(false);
    }
    ctx.state.cancel_inputs();
    if ctx.state.mode_fast() != TakeoverMode::Blocked {
        ctx.state
            .set_session_mode(false, TakeoverMode::Idle, Some(reason.to_string()), false);
    }
    if let Some(w) = ctx.app.get_webview_window(NOTICE) {
        let _ = w.hide();
    }
}

pub fn notify(ctx: &ServerCtx, compact: bool) -> bool {
    if let Some(w) = ctx.app.get_webview_window(NOTICE) {
        let _ = w.unminimize();
        let height = if compact { STRIP_HEIGHT } else { NOTICE_HEIGHT };
        let _ = w.set_size(tauri::LogicalSize::new(NOTICE_WIDTH, height));
        if w.show().is_err() {
            return false;
        }
        if !compact {
            let _ = w.set_focus();
        }
        return true;
    }
    false
}

pub fn watchdog(ctx: ServerCtx) {
    tauri::async_runtime::spawn(async move {
        let mut last_layout = None;
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let readonly = ctx.state.config.read().remote_read_only;
            let (id, expire, settled, compact) = {
                let mut slot = ctx.host.session.lock();
                let Some(s) = slot.as_mut() else { continue };
                let now = Instant::now();
                let old = s.revision;
                s.update(now, readonly);
                if s.revision != old {
                    ctx.state.cancel_inputs();
                }
                (
                    s.id,
                    s.expired(now),
                    s.phase != Phase::Pending || s.changed.elapsed() > Duration::from_millis(800),
                    !matches!(s.phase, Phase::Pending | Phase::Requesting),
                )
            };
            let window = ctx.app.get_webview_window(NOTICE);
            let minimized = window
                .as_ref()
                .is_some_and(|w| w.is_minimized().unwrap_or(false));
            if expire
                || (settled
                    && !minimized
                    && window
                        .as_ref()
                        .is_none_or(|w| !w.is_visible().unwrap_or(false)))
            {
                finish(
                    &ctx,
                    "共享已断开",
                    |s| s.id == id && (!expire || s.expired(Instant::now())),
                    !expire,
                );
            } else if !minimized
                && last_layout != Some((id, compact))
                && let Some(w) = window
            {
                let height = if compact { STRIP_HEIGHT } else { NOTICE_HEIGHT };
                if w.set_size(tauri::LogicalSize::new(NOTICE_WIDTH, height))
                    .is_ok()
                {
                    last_layout = Some((id, compact));
                }
            }
        }
    });
}

#[tauri::command]
pub fn share_notice(
    window: WebviewWindow,
    ctx: tauri::State<'_, ServerCtx>,
) -> Result<Value, String> {
    if window.label() != NOTICE {
        return Err("授权仅限被控端提示窗口".into());
    }
    let slot = ctx.host.session.lock();
    Ok(match slot.as_ref() {
        None => Value::Null,
        Some(s) => json!({"decision":s.decision,"phase":s.phase,"name":s.caller,
            "code":s.id.simple().to_string()[..6].to_uppercase(),"readOnly":s.readonly,"localPause":s.local_pause,"activity":s.activity}),
    })
}

#[tauri::command]
pub async fn share_decide(
    window: WebviewWindow,
    ctx: tauri::State<'_, ServerCtx>,
    decision: String,
    action: String,
) -> Result<(), String> {
    if window.label() != NOTICE
        || !window.is_visible().unwrap_or(false)
        || window.is_minimized().unwrap_or(true)
    {
        return Err("请在本机授权窗口中确认".into());
    }
    let nonce = Uuid::parse_str(&decision).map_err(|_| "过期的申请")?;
    if action == "stop" {
        suspend_if(&ctx, "本机用户已结束共享", |s| s.decision == nonce);
        return Ok(());
    }
    if action == "pause" {
        ctx.state.cancel_inputs();
    }
    let _operation = ctx.host.operation.lock().await;
    let mut slot = ctx.host.session.lock();
    let s = slot.as_mut().ok_or("会话已结束")?;
    if s.expired(Instant::now()) {
        return Err("申请已失效".into());
    }
    if s.phase == Phase::Requesting && s.changed.elapsed() >= DECISION {
        return Err("接管申请已超时".into());
    }
    let initial = s.phase == Phase::Pending;
    if ctx.state.config.read().remote_read_only && action == "allow" {
        return Err("本机仅允许观屏".into());
    }
    s.local_action(nonce, &action)?;
    if initial && action == "allow" {
        ctx.host
            .suspended
            .store(false, std::sync::atomic::Ordering::Release);
    }
    if initial || action == "resume" {
        reset_ai(&ctx);
    }
    ctx.state.set_session_mode(
        true,
        TakeoverMode::Thinking,
        Some(s.activity.into()),
        initial,
    );
    Ok(())
}

pub fn require_session<'a>(
    slot: &'a mut Option<Session>,
    id: Uuid,
) -> Result<&'a mut Session, &'static str> {
    slot.as_mut()
        .filter(|s| s.id == id && !s.expired(Instant::now()))
        .ok_or("共享已结束或被拒绝，请重新申请")
}

pub fn reset_ai(ctx: &ServerCtx) {
    *ctx.state.last_capture_transform.write() = None;
    ctx.state.last_som_elements.write().clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn display() -> Screen {
        Screen {
            monitor: 1,
            left: -1920,
            top: 40,
            width: 1920,
            height: 1080,
        }
    }
    fn approved() -> Session {
        let mut s = Session::new(Uuid::new_v4(), "test".into(), false);
        s.local_action(s.decision, "allow").unwrap();
        s.on_frame(display(), Instant::now());
        s
    }
    #[test]
    fn background_grants_are_bounded_and_cannot_resume_a_handoff() {
        let mut s = Session::new(Uuid::new_v4(), "desk".into(), false);
        assert!(s.refresh_mcp("desk").is_err());
        s.start_trusted();
        assert!(s.refresh_mcp("desk").is_err());
        s.background = true;
        assert!(s.refresh_mcp("other").is_err());
        assert!(s.response().get("ai_key").is_none());
        s.refresh_mcp("desk").unwrap();
        let key = s.ai_key.to_string();
        let click = json!({"action":"click"});
        assert!(s.frames.is_empty());
        assert!(s.allow_ai(Some(&key), "cua_mouse_action", &click).is_ok());
        assert!(s.viewer_action("take", s.revision, 0, 0).is_err());
        assert!(s.expired(s.updated + MCP_LEASE + Duration::from_millis(1)));
        s.ticket = Some(Instant::now() - FRAME_AGE);
        assert!(s.allow_ai(Some(&key), "cua_mouse_action", &click).is_err());
        s.refresh_mcp("desk").unwrap();
        let frame = s.on_frame(display(), Instant::now());
        s.viewer_action("take", s.revision, frame, display().monitor)
            .unwrap();
        let last = s.updated;
        s.refresh_mcp("desk").unwrap();
        assert_eq!(last, s.updated);
        assert!(s.response().get("ai_key").is_none());
        let frame = s.on_frame(display(), Instant::now());
        s.viewer_action("resume", s.revision, frame, display().monitor)
            .unwrap();
        s.refresh_mcp("desk").unwrap();
        assert!(
            s.allow_ai(Some(&key), "cua_screenshot", &json!({}))
                .is_err()
        );
        assert!(
            s.allow_ai(Some(&s.ai_key.to_string()), "cua_mouse_action", &click)
                .is_err()
        );
        s.local_action(s.decision, "pause").unwrap();
        s.refresh_mcp("desk").unwrap();
        assert!(s.response().get("ai_key").is_none());
        s.update(Instant::now(), true);
        assert!(s.refresh_mcp("desk").is_err());
    }

    #[test]
    fn verified_controller_skips_both_prompts_but_preserves_local_limits() {
        let mut s = Session::new(Uuid::new_v4(), "test".into(), false);
        s.start_trusted();
        assert_eq!(s.phase, Phase::Watching);
        assert!(s.response().get("ai_key").is_none());
        assert!(s.viewer_action("take", s.revision, 0, 1).is_err());
        s.on_frame(display(), Instant::now());
        let key = s.ai_key.to_string();
        s.viewer_action("take", s.revision, s.frame, 1).unwrap();
        assert_eq!(s.phase, Phase::Manual);
        assert!(
            s.allow_ai(Some(&key), "cua_screenshot", &json!({}))
                .is_err()
        );
        s.on_frame(display(), Instant::now());
        s.viewer_action("resume", s.revision, s.frame, 1).unwrap();
        assert!(s.needs_screenshot);
        s.local_action(s.decision, "pause").unwrap();
        s.on_frame(display(), Instant::now());
        assert!(s.viewer_action("take", s.revision, s.frame, 1).is_err());
        assert!(s.viewer_action("resume", s.revision, s.frame, 1).is_err());
        let mut view = Session::new(Uuid::new_v4(), "test".into(), true);
        view.start_trusted();
        view.on_frame(display(), Instant::now());
        assert!(
            view.viewer_action("take", view.revision, view.frame, 1)
                .is_err()
        );
        assert!(
            view.allow_ai(Some(&view.ai_key.to_string()), "cua_screenshot", &json!({}))
                .is_err()
        );
    }
    #[test]
    fn viewer_cannot_authorize_or_replay_a_decision() {
        let mut s = Session::new(Uuid::new_v4(), "test".into(), false);
        assert!(s.viewer_action("allow", 1, 0, 1).is_err());
        assert!(s.local_action(Uuid::new_v4(), "allow").is_err());
        assert!(s.response().get("ai_key").is_none());
        let old = s.decision;
        s.local_action(old, "allow").unwrap();
        assert!(s.response().get("ai_key").is_none());
        s.on_frame(display(), Instant::now());
        s.viewer_action("take", s.revision, s.frame, 1).unwrap();
        assert!(s.local_action(old, "allow").is_err());
        assert_eq!(s.phase, Phase::Requesting);
    }
    #[test]
    fn only_a_fresh_screenshot_restores_ai_after_handoff() {
        let mut s = approved();
        let old = s.ai_key.to_string();
        let input = json!({"action":"click"});
        assert!(s.allow_ai(Some(&old), "cua_mouse_action", &input).is_ok());
        s.viewer_action("take", s.revision, s.frame, 1).unwrap();
        assert!(s.allow_ai(Some(&old), "cua_mouse_action", &input).is_err());
        s.local_action(s.decision, "allow").unwrap();
        assert!(
            s.allow_ai(
                Some(&s.ai_key.to_string()),
                "cua_session_control",
                &json!({"action":"resume"})
            )
            .is_err()
        );
        s.viewer_action("release", s.revision, 0, 1).unwrap();
        assert_eq!(s.phase, Phase::Paused);
        assert!(s.viewer_action("resume", s.revision, s.frame, 1).is_err());
        s.on_frame(display(), Instant::now());
        s.viewer_action("resume", s.revision, s.frame, 1).unwrap();
        s.on_frame(display(), Instant::now());
        let key = s.ai_key.to_string();
        assert_ne!(old, key);
        assert!(
            s.allow_ai(Some(&old), "cua_screenshot", &json!({}))
                .is_err()
        );
        assert!(s.allow_ai(Some(&key), "cua_mouse_action", &input).is_err());
        assert!(s.allow_ai(Some(&key), "cua_screenshot", &json!({})).is_ok());
        s.needs_screenshot = false;
        assert!(s.allow_ai(Some(&key), "cua_mouse_action", &input).is_ok());
        assert!(
            s.allow_ai(Some(&key), "cua_flight_log", &json!({}))
                .is_err()
        );
    }
    #[test]
    fn local_pause_and_read_only_cannot_be_overridden() {
        let mut s = approved();
        s.local_action(s.decision, "pause").unwrap();
        s.on_frame(display(), Instant::now());
        assert!(s.viewer_action("resume", s.revision, s.frame, 1).is_err());
        assert!(s.viewer_action("take", s.revision, s.frame, 1).is_err());
        s.local_action(s.decision, "resume").unwrap();
        s.update(Instant::now(), true);
        s.on_frame(display(), Instant::now());
        assert!(s.viewer_action("take", s.revision, s.frame, 1).is_err());
        assert!(s.response().get("ai_key").is_none());
        let mut s = Session::new(Uuid::new_v4(), "test".into(), false);
        s.update(Instant::now(), true);
        assert_eq!(s.phase, Phase::Pending);
        assert!(s.local_action(s.decision, "allow").is_err());
        s.local_action(s.decision, "observe").unwrap();
        assert!(s.readonly);
    }
    #[test]
    fn stale_frames_or_changed_monitors_never_authorize_clicks() {
        let mut s = approved();
        assert!(s.allowed_frame(s.frame, 0).is_err());
        let old = s.frame;
        s.on_frame(
            Screen {
                width: 1280,
                ..display()
            },
            Instant::now(),
        );
        assert!(s.allowed_frame(old, 1).is_err());
        s.viewer_action("take", s.revision, s.frame, 1).unwrap();
        s.local_action(s.decision, "allow").unwrap();
        s.on_frame(display(), Instant::now() - FRAME_AGE);
        assert!(s.allowed_frame(s.frame, 1).is_err());
        s.update(Instant::now(), false);
        assert_eq!(s.phase, Phase::Paused);
        assert!(s.expired(Instant::now() + Duration::from_secs(7)));
    }
    #[test]
    fn consent_and_take_requests_expire_despite_continued_polling() {
        let mut s = Session::new(Uuid::new_v4(), "test".into(), false);
        s.changed = Instant::now() - DECISION;
        assert!(s.expired(Instant::now() + Duration::from_millis(1)));
        let mut s = approved();
        s.viewer_action("take", s.revision, s.frame, 1).unwrap();
        let old = s.decision;
        s.update(Instant::now() + DECISION + Duration::from_secs(1), false);
        assert_eq!(s.phase, Phase::Paused);
        assert!(s.local_action(old, "allow").is_err());
    }
}
