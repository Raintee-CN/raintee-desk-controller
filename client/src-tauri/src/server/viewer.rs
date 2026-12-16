//! Local-only broker. The webview knows a UI generation, never the remote
//! session capability, AI grant or paired device secret.
use super::{CallerContext, ServerCtx, sharing_api::Request};
use axum::{Extension, Json, extract::State, http::StatusCode};
use lingkong_core::config::{RemoteDevice, load_device_roster};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tauri::Manager;
use uuid::Uuid;

fn visible(ctx: &ServerCtx) -> bool {
    ctx.app
        .get_webview_window("main")
        .is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(true))
}

#[derive(Clone)]
struct Link {
    ui: Uuid,
    session: Uuid,
    device: RemoteDevice,
    revision: u64,
    grant: Option<Uuid>,
    last_frame: Option<Instant>,
    // Include pending consent, where there is a live link but no image yet.
    last_contact: Instant,
    paused: bool,
    changing: bool,
    readonly: bool,
}
impl Link {
    fn new(ui: Uuid, device: RemoteDevice) -> Self {
        Self {
            ui,
            session: Uuid::new_v4(),
            device,
            revision: 0,
            grant: None,
            last_frame: None,
            last_contact: Instant::now(),
            paused: false,
            changing: false,
            readonly: false,
        }
    }

    fn matches(&self, device: &RemoteDevice) -> bool {
        self.device.id == device.id
            && self.device.url == device.url
            && self.device.token == device.token
    }
    fn update(&mut self, reply: &mut Value) {
        let grant = reply
            .as_object_mut()
            .and_then(|v| v.remove("ai_key"))
            .and_then(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()));
        let Some(revision) = reply["revision"].as_u64() else {
            return;
        };
        if revision < self.revision {
            return;
        }
        if revision > self.revision {
            self.last_frame = None;
        }
        self.last_contact = Instant::now();
        self.revision = revision;
        self.readonly = reply["readOnly"] == true && reply["phase"] != "pending";
        self.paused = matches!(
            reply["phase"].as_str(),
            Some("manual" | "paused" | "requesting")
        );
        if reply["image"].is_string() {
            self.last_frame = Some(Instant::now())
        }
        self.grant = if reply["phase"] == "watching" && !self.readonly {
            grant
        } else {
            None
        };
    }
    fn key(&self) -> Result<Option<Uuid>, &'static str> {
        if self.paused || self.changing {
            return Err("人工接管或 AI 已暂停，请等待交还后重新截图");
        }
        if self.readonly {
            return Err("被控端只同意观屏");
        }
        Ok(self.grant.filter(|_| {
            self.last_frame
                .is_some_and(|t| t.elapsed() < super::share::FRAME_AGE)
        }))
    }
}
pub struct Viewer {
    pub client: reqwest::Client,
    current: Mutex<Option<Link>>,
}
pub fn valid_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|u| {
        matches!(u.scheme(), "https" | "http")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    })
}
fn paired(id: &str) -> Option<RemoteDevice> {
    load_device_roster()
        .devices
        .into_iter()
        .find(|d| d.id == id && d.id != "local" && !d.token.is_empty() && valid_url(&d.url))
}
impl Viewer {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(4))
            .build()
            .expect("create viewer transport");
        Self {
            client,
            current: Mutex::new(None),
        }
    }
    pub(super) fn has_session(&self) -> bool {
        // A crashed webview may never send "stop". After the host's lease
        // expires it cannot receive inputs from this link anymore.
        self.current.try_lock().is_none_or(|slot| {
            slot.as_ref()
                .is_some_and(|link| link.last_contact.elapsed() <= super::share::LEASE)
        })
    }
    async fn send(
        &self,
        link: &Link,
        label: &str,
        payload: &Request,
    ) -> Result<Value, &'static str> {
        let mut response = self
            .client
            .post(format!(
                "{}/api/share",
                link.device.url.trim_end_matches('/')
            ))
            .bearer_auth(&link.device.token)
            .header("X-LingKong-Caller", label)
            .json(payload)
            .send()
            .await
            .map_err(|_| "无法连接被控端，请检查网络")?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err("鉴权失败，请检查远程开关和配对信息"),
            404 | 405 => return Err("被控端未提供桌面共享，请将两端更新至 v0.7.0"),
            _ => return Err("未能建立共享，请检查被控端版本和网络"),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "共享连接中断")? {
            if body.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err("画面超出大小限制");
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|_| "被控端响应格式异常")
    }
}
#[derive(Deserialize)]
pub struct Device {
    device: String,
}
pub async fn key(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(req): Json<Device>,
) -> Result<Json<Value>, StatusCode> {
    if caller.is_remote {
        return Err(StatusCode::FORBIDDEN);
    }
    if !visible(&ctx) {
        return Ok(Json(json!({"ok":false,"error":"请打开主控窗口查看画面"})));
    }
    let start = Instant::now();
    let mut expected = None;
    let reason = loop {
        {
            let active = ctx.viewer.current.lock();
            if let Some(link) = active.as_ref().filter(|l| l.device.id == req.device) {
                if expected.is_some_and(|id| id != link.ui) {
                    break "共享已切换";
                }
                expected = Some(link.ui);
                match link.key() {
                    Err(message) => break message,
                    Ok(Some(grant)) => {
                        if !paired(&req.device)
                            .as_ref()
                            .is_some_and(|d| link.matches(d))
                        {
                            break "配对信息已更改";
                        }
                        return Ok(Json(json!({"ok":true,"session":grant})));
                    }
                    Ok(None) => {}
                }
            } else if expected.is_some() || start.elapsed() > Duration::from_secs(2) {
                break "请在主控端打开该设备的实时画面";
            }
        }
        if start.elapsed() > Duration::from_secs(10) {
            break "等待被控端确认观屏超时";
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    Ok(Json(json!({"ok":false,"error":reason})))
}
pub async fn proxy(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(value): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    if caller.is_remote {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(Json(
        forward(&ctx, value)
            .await
            .unwrap_or_else(|error| json!({"ok":false,"error":error})),
    ))
}
async fn forward(ctx: &ServerCtx, mut value: Value) -> Result<Value, &'static str> {
    let viewer = &ctx.viewer;
    let map = value.as_object_mut().ok_or("请求无效")?;
    let ui: Uuid = serde_json::from_value(map.remove("link").unwrap_or_default())
        .map_err(|_| "窗口标识无效")?;
    let id: String =
        serde_json::from_value(map.remove("device").unwrap_or_default()).map_err(|_| "设备无效")?;
    map.insert("id".into(), json!(Uuid::nil()));
    let mut r: Request = serde_json::from_value(value).map_err(|_| "共享参数无效")?;
    let stop = r.action == "stop";
    if !stop && !visible(ctx) {
        return Err("窗口已隐藏，停止共享");
    }
    let link = {
        let mut slot = viewer.current.lock();
        if r.action == "open" {
            let device = paired(&id).ok_or("设备未配对或地址无效")?;
            if slot.as_ref().is_some_and(|old| {
                old.last_frame
                    .is_some_and(|t| t.elapsed() < super::share::LEASE)
            }) {
                return Err("请先结束上一个观屏会话");
            }
            slot.replace(Link::new(ui, device));
        }
        let current = slot
            .as_mut()
            .filter(|l| l.ui == ui && l.device.id == id)
            .ok_or("当前观屏会话已改变")?;
        if !stop && !paired(&id).as_ref().is_some_and(|d| current.matches(d)) {
            *slot = None;
            return Err("配对信息已改变，请重新连接");
        }
        if matches!(r.action.as_str(), "take" | "pause" | "release" | "resume") {
            if current.changing {
                return Err("正在交接控制权");
            }
            current.grant = None;
            current.changing = true;
        }
        let link = current.clone();
        if stop {
            *slot = None;
        }
        link
    };
    r.id = link.session;
    let label = ctx.state.config.read().device_id.clone();
    let started = Instant::now();
    let response = viewer.send(&link, &label, &r).await;
    if stop {
        return Ok(json!({"ok":true,"phase":"ended"}));
    }
    let mut slot = viewer.current.lock();
    let current = slot
        .as_mut()
        .filter(|l| l.ui == ui && l.session == link.session)
        .ok_or("旧请求已丢弃")?;
    if matches!(r.action.as_str(), "take" | "pause" | "release" | "resume") {
        current.changing = false;
    }
    let mut reply = response?;
    if reply["ok"] != true {
        return Ok(
            json!({"ok":false,"error":reply["error"].as_str().unwrap_or("操作失败").chars().take(96).collect::<String>()}),
        );
    }
    if r.action == "frame" && started.elapsed() >= super::share::FRAME_AGE {
        current.grant = None;
        return Err("画面传输超时，已停止共享");
    }
    current.update(&mut reply);
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Link {
        Link::new(
            Uuid::new_v4(),
            RemoteDevice {
                id: "test".into(),
                name: "".into(),
                url: "https://example.invalid".into(),
                token: "fixture".into(),
                note: "".into(),
            },
        )
    }

    #[test]
    fn viewer_blocks_updates_from_pending_consent_until_stop_or_lease_expiry() {
        let viewer = Viewer::new();
        assert!(!viewer.has_session());
        *viewer.current.lock() = Some(fixture());
        assert!(viewer.has_session());
        {
            let mut current = viewer.current.lock();
            let link = current.as_mut().unwrap();
            link.last_contact -= crate::server::share::LEASE + Duration::from_secs(1);
        }
        assert!(!viewer.has_session());
        viewer
            .current
            .lock()
            .as_mut()
            .unwrap()
            .update(&mut json!({"phase":"pending","revision":1}));
        assert!(viewer.has_session());
        viewer.current.lock().take();
        assert!(!viewer.has_session());
    }

    #[test]
    fn keys_are_ephemeral_and_never_forwarded() {
        let mut l = fixture();
        let grant = Uuid::new_v4();
        let mut r = json!({"revision":1,"phase":"watching","ai_key":grant});
        l.update(&mut r);
        assert!(l.key().unwrap().is_none() && r.get("ai_key").is_none());
        r["image"] = json!("test");
        r["ai_key"] = json!(grant);
        l.update(&mut r);
        assert_eq!(l.key().unwrap(), Some(grant));
        l.changing = true;
        r["ai_key"] = json!(grant);
        l.update(&mut r);
        assert!(l.key().is_err());
        l.changing = false;
        l.update(&mut json!({"revision":2,"phase":"manual"}));
        r["ai_key"] = json!(grant);
        l.update(&mut r);
        assert!(r.get("ai_key").is_none() && l.key().is_err());
        l.update(&mut json!({"revision":3,"phase":"watching","readOnly":true,"ai_key":grant}));
        assert!(l.key().is_err());
    }
    #[test]
    fn reject_unsafe_device_urls() {
        assert!(!valid_url("https://user@example.invalid"));
        assert!(!valid_url("https://example.invalid?q=1"));
        assert!(!valid_url("file:///temp"));
        assert!(valid_url("https://example.invalid/d/123"));
    }
}

#[cfg(test)]
mod handoff {
    use super::*;
    use crate::server::share::{Screen, Session};
    #[test]
    fn viewer_and_host_negotiate_with_independent_approval_and_new_keys() {
        let device = RemoteDevice {
            id: "test".into(),
            name: String::new(),
            url: "https://example.invalid".into(),
            token: "fixture".into(),
            note: String::new(),
        };
        let mut link = Link::new(Uuid::new_v4(), device);
        let mut host = Session::new(link.session, "fixture".into(), false);
        let screen = Screen {
            monitor: 0,
            left: 0,
            top: 0,
            width: 1600,
            height: 900,
        };
        let sync = |link: &mut Link, host: &mut Session| {
            host.on_frame(screen, Instant::now());
            let mut message = host.response();
            message["image"] = json!("synthetic");
            link.update(&mut message);
            assert!(message.get("ai_key").is_none());
        };
        link.update(&mut host.response());
        assert_eq!(link.key().unwrap(), None);
        host.local_action(host.decision, "allow").unwrap();
        sync(&mut link, &mut host);
        let initial = link.key().unwrap().unwrap().to_string();
        let click = json!({"action":"click"});
        host.allow_ai(Some(&initial), "cua_mouse_action", &click)
            .unwrap();
        host.viewer_action("take", link.revision, host.frame, 0)
            .unwrap();
        link.update(&mut host.response());
        assert!(link.key().is_err());
        host.local_action(host.decision, "allow").unwrap();
        sync(&mut link, &mut host);
        assert!(link.key().is_err());
        assert!(
            host.allow_ai(Some(&initial), "cua_mouse_action", &click)
                .is_err()
        );
        host.viewer_action("resume", link.revision, host.frame, 0)
            .unwrap();
        link.update(&mut host.response());
        assert!(link.key().unwrap().is_none());
        sync(&mut link, &mut host);
        let next = link.key().unwrap().unwrap().to_string();
        assert_ne!(initial, next);
        assert!(
            host.allow_ai(Some(&next), "cua_mouse_action", &click)
                .is_err()
        );
        assert!(
            host.allow_ai(Some(&next), "cua_screenshot", &json!({}))
                .is_ok()
        );
    }
}
