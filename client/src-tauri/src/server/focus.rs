//! Device focus is UI metadata. It never authorizes viewing or input.
use super::{CallerContext, ServerCtx};
use axum::{Extension, Json, extract::State, http::StatusCode};
use lingkong_core::config::load_device_roster;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::LazyLock,
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager};

const MAX_SOURCES: usize = 8;
const EXPIRY: Duration = Duration::from_secs(60);
static HISTORY: LazyLock<Mutex<History>> = LazyLock::new(Default::default);

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    source: String,
    device: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    monitor: Option<u8>,
    action: String,
}

impl Notice {
    fn valid(&self) -> bool {
        self.source
            .strip_prefix("mcp-")
            .is_some_and(|s| s.parse::<u32>().is_ok_and(|n| n > 0 && s == n.to_string()))
            && !self.device.is_empty()
            && self.device.len() <= 128
            && self
                .device
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && matches!(
                self.action.as_str(),
                "cua_device_manage"
                    | "cua_session_control"
                    | "cua_screenshot"
                    | "cua_mouse_action"
                    | "cua_click_element"
                    | "cua_keyboard_action"
                    | "cua_window_manage"
                    | "cua_privacy_shield"
                    | "cua_flight_log"
            )
    }
}

#[derive(Clone, Serialize)]
struct Target {
    #[serde(flatten)]
    notice: Notice,
    seq: u64,
    #[serde(skip)]
    seen: Instant,
}

#[derive(Default)]
struct History {
    sequence: u64,
    targets: VecDeque<Target>,
}

impl History {
    fn expire(&mut self, now: Instant) {
        self.targets.retain(|t| now.duration_since(t.seen) < EXPIRY);
    }

    fn observe(&mut self, mut notice: Notice, now: Instant) -> Option<Target> {
        self.expire(now);
        if let Some(index) = self
            .targets
            .iter()
            .position(|t| t.notice.source == notice.source)
        {
            let prev = &self.targets[index];
            // Keyboard/tool calls without a monitor keep the same device's last screen.
            if notice.monitor.is_none() && prev.notice.device == notice.device {
                notice.monitor = prev.notice.monitor;
            }
            if prev.notice == notice && now.duration_since(prev.seen) < Duration::from_millis(100) {
                return None;
            }
            self.targets.remove(index);
        }
        self.sequence += 1;
        let current = Target {
            notice,
            seq: self.sequence,
            seen: now,
        };
        self.targets.push_front(current.clone());
        self.targets.truncate(MAX_SOURCES);
        Some(current)
    }
}

pub async fn report(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(notice): Json<Notice>,
) -> StatusCode {
    if caller.is_remote {
        return StatusCode::FORBIDDEN;
    }
    // A caller cannot inject arbitrary labels, URLs or an unregistered destination.
    if !notice.valid()
        || (notice.device != "local"
            && !load_device_roster().devices.iter().any(|d| {
                d.id == notice.device
                    && d.id != d.token
                    && !d.id.eq_ignore_ascii_case("local")
                    && d.id != "本机"
            }))
    {
        return StatusCode::BAD_REQUEST;
    }
    let entry = HISTORY.lock().observe(notice, Instant::now());
    if let Some(entry) = entry {
        if entry.notice.device != "local" {
            if let Some(w) = ctx.app.get_webview_window("main") {
                if !w.is_visible().unwrap_or(true) {
                    let _ = w.show();
                }
                if w.is_minimized().unwrap_or(false) {
                    let _ = w.unminimize();
                }
            }
        }
        let _ = ctx.app.emit_to("main", "ai-focus", entry);
    }
    StatusCode::NO_CONTENT
}

pub async fn recent(
    Extension(caller): Extension<CallerContext>,
) -> Result<Json<Value>, StatusCode> {
    if caller.is_remote {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut history = HISTORY.lock();
    history.expire(Instant::now());
    Ok(Json(json!({ "ok": true, "targets": history.targets })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(source: usize) -> Notice {
        Notice {
            source: format!("mcp-{source}"),
            device: "dev-test".into(),
            monitor: Some(1),
            action: "cua_screenshot".into(),
        }
    }

    #[test]
    fn history_keeps_latest_per_source_without_mixing_monitors() {
        let mut h = History::default();
        let t = Instant::now();
        assert_eq!(h.observe(sample(1), t).unwrap().seq, 1);
        assert!(h.observe(sample(1), t).is_none());
        h.observe(sample(2), t);
        let mut n = sample(1);
        n.monitor = None;
        n.action = "cua_keyboard_action".into();
        let update = h.observe(n.clone(), t).unwrap();
        assert_eq!(update.notice.monitor, Some(1));
        assert_eq!(update.seq, 3);
        assert_eq!(h.targets.len(), 2);
        n.device = "local".into();
        let change = h.observe(n, t).unwrap();
        assert!(change.notice.monitor.is_none());
        assert_eq!(h.targets[0].notice.device, "local");
        assert_eq!(h.targets[1].notice.source, "mcp-2");
    }

    #[test]
    fn history_is_bounded_and_expires() {
        let mut h = History::default();
        let t = Instant::now();
        for i in 1..=20 {
            h.observe(sample(i), t);
        }
        assert_eq!(h.targets.len(), MAX_SOURCES);
        h.expire(t + EXPIRY);
        assert!(h.targets.is_empty());
    }

    #[test]
    fn input_metadata_is_allowlisted() {
        let mut n = sample(1);
        assert!(n.valid());
        let mut data = serde_json::to_value(&n).unwrap();
        data["text"] = json!("not allowed");
        assert!(serde_json::from_value::<Notice>(data).is_err());
        n.device = "invalid/path".into();
        assert!(!n.valid());
        n = sample(1);
        n.action = "unsupported".into();
        assert!(!n.valid());
        assert!(!sample(0).valid());
    }
}
