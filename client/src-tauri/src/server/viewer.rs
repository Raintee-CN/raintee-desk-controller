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
    stream: std::sync::Arc<super::v3::Transport>,
    // A nil generation has no attached webview. Only the native broker
    // can own such a link, and only after an MCP-specific signature.
    background: bool,
    ui: Uuid,
    session: Uuid,
    device: RemoteDevice,
    revision: u64,
    grant: Option<Uuid>,
    last_frame: Option<Instant>,
    frame_limit: u32,
    missed: u8,
    // Include pending consent, where there is a live link but no image yet.
    last_contact: Instant,
    paused: bool,
    changing: bool,
    readonly: bool,
}
impl Link {
    fn new(ui: Uuid, device: RemoteDevice) -> Self {
        Self {
            stream: Default::default(),
            ui,
            background: false,
            session: Uuid::new_v4(),
            device,
            revision: 0,
            grant: None,
            last_frame: None,
            frame_limit: 1600,
            missed: 0,
            last_contact: Instant::now(),
            paused: false,
            changing: false,
            readonly: false,
        }
    }

    fn alive(&self) -> bool {
        self.last_contact.elapsed()
            <= if self.background {
                super::share::MCP_LEASE
            } else {
                super::share::LEASE
            }
    }
    fn detach(&mut self) {
        self.ui = Uuid::nil();
        self.last_frame = None;
        self.grant = None;
        self.missed = 0;
        self.stream = Default::default();
        self.stream.enable(true);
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
    fn frame_result(&mut self, reply: &mut Value, elapsed: Duration) -> Result<(), &'static str> {
        // Drop stale pixels and grants together. Never replay an input while
        // changing transport. The remote capture clock still enforces its lease.
        if reply["recovering"] == true || elapsed >= super::share::FRAME_AGE {
            self.last_frame = None;
            self.grant = None;
            self.frame_limit = 640;
            self.missed = self.missed.saturating_add(1);
            if self.missed >= 2 {
                return Err("连续画面超时，已停止共享");
            }
            *reply = json!({"ok":true,"recovering":true});
        } else if reply["image"].is_string() {
            self.missed = 0;
            // Adapt even for a fixed-size viewer. Two frames may be in flight.
            if elapsed >= Duration::from_millis(400) {
                self.frame_limit = 640;
            } else if elapsed >= Duration::from_millis(200) {
                self.frame_limit = self.frame_limit.min(1280).saturating_sub(240).max(640);
            } else if elapsed < Duration::from_millis(110) {
                self.frame_limit = (self.frame_limit + 80).min(1600);
            }
        }
        Ok(())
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
    opening: tokio::sync::Mutex<()>,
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
            opening: Default::default(),
        }
    }
    pub(super) fn has_session(&self) -> bool {
        // A crashed webview may never send "stop". After the host's lease
        // expires it cannot receive inputs from this link anymore.
        self.current
            .try_lock()
            .is_none_or(|slot| slot.as_ref().is_some_and(Link::alive))
    }
    async fn proof(&self, link: &Link, label: &str, r: &mut Request) -> Result<(), &'static str> {
        let action = std::mem::replace(&mut r.action, "challenge".into());
        r.proof = None;
        let challenge = self.legacy(link, label, r).await?;
        r.action = action;
        if link.background {
            if challenge["mcp"] != true {
                return Err("后台调用需要两端升级至 v0.17.2");
            }
            if challenge["readOnly"] == true {
                return Err("被控端仅允许观屏");
            }
            if challenge["suspended"] == true {
                return Err("被控端已暂停自动连接，请等待用户恢复");
            }
        }
        if let (Some(host), Some(nonce)) = (
            challenge["host"].as_str(),
            challenge["nonce"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok()),
        ) {
            if link
                .device
                .url
                .rsplit_once("/relay/")
                .is_none_or(|(_, target)| target.trim_end_matches('/') == host)
            {
                r.proof = super::controller::sign(label, host, r.id, nonce, link.background);
            }
        }
        if link.background && r.proof.is_none() {
            return Err("被控端未信任此主控，无法后台连接");
        }
        Ok(())
    }

    // Never synthesize a frame or reuse a viewer grant while detached.
    // The remote issues a short-lived ticket on demand, without screen capture.
    async fn mcp(
        &self,
        ctx: &ServerCtx,
        id: &str,
        finish: bool,
    ) -> Result<Option<Value>, &'static str> {
        let _guard = self.opening.lock().await;
        let device = paired(id).ok_or("设备未配对或地址无效")?;
        let label = ctx.state.config.read().device_id.clone();
        let existing = self.current.lock().as_ref().filter(|l| l.alive()).cloned();
        // A completed task must not create a new session to stop it. Only
        // release an unattended MCP link, never another target or a human.
        if finish && existing.as_ref().is_none_or(|l| !l.matches(&device)) {
            return Ok(Some(json!({"ok":true,"finished":true})));
        }
        if let Some(old) = &existing {
            if old.changing {
                return Err("人工接管或 AI 已暂停，请等待交还后重新截图");
            }
            if finish && (old.paused || !old.ui.is_nil() || !old.background) {
                return Ok(None);
            }
            if finish || !old.matches(&device) {
                if !old.ui.is_nil() || old.paused || !old.background {
                    return Err("请先结束上一个观屏会话");
                }
                let close = Request {
                    id: old.session,
                    action: "stop".into(),
                    ..Default::default()
                };
                if self.legacy(old, &label, &close).await?["ok"] != true {
                    return Err("未能确认共享已结束");
                }
                self.current.lock().take_if(|v| v.session == old.session);
                if finish {
                    return Ok(Some(json!({"ok":true,"finished":true})));
                }
            } else if !old.background || (!old.ui.is_nil() && visible(ctx)) {
                // Interactive observers retain the existing frame/hand-off checks.
                return Ok(None);
            }
        }
        let old = existing.filter(|l| l.matches(&device));
        let opening = old.is_none();
        let mut link = old.unwrap_or_else(|| Link::new(Uuid::nil(), device));
        link.background = true;
        let mut request = Request {
            id: link.session,
            action: if opening { "mcp-open" } else { "mcp-key" }.into(),
            ..Default::default()
        };
        if opening {
            self.proof(&link, &label, &mut request).await?;
        }
        let mut reply = self.legacy(&link, &label, &request).await?;
        if reply["ok"] != true || reply["trusted"] != true {
            if reply["ended"] == true {
                self.current.lock().take_if(|v| v.session == link.session);
                return Err("共享已结束，请检查被控端状态");
            }
            return Err("被控端未允许后台连接或已在共享");
        }
        if !paired(id).is_some_and(|d| link.matches(&d)) {
            return Err("配对信息已更改");
        }
        let mut current = self.current.lock();
        let active = if opening {
            link.stream.enable(reply["v3"] == true);
            current.insert(link)
        } else {
            current
                .as_mut()
                .filter(|v| v.session == link.session && v.ui == link.ui)
                .ok_or("共享已切换")?
        };
        active.update(&mut reply);
        if active.paused || active.changing {
            return Err("人工接管或 AI 已暂停，请等待交还后重新截图");
        }
        let grant = active.grant.ok_or("被控端未允许后台连接或已在共享")?;
        Ok(Some(json!({"ok":true,"session":grant,"v3":false})))
    }
    async fn send(&self, link: &Link, label: &str, r: &Request) -> Result<Value, &'static str> {
        if r.action == "frame"
            && link.last_frame.is_some()
            && !link.changing
            && !link.stream.active()
            && link.stream.start_once()
        {
            let offer = Request {
                id: link.session,
                action: "v3".into(),
                revision: r.revision,
                monitor: 0,
                frame: 0,
                sequence: 0,
                width: 0,
                input: None,
                proof: None,
            };
            let switched = tokio::time::timeout(Duration::from_millis(1350), async {
                let info = self.legacy(link, label, &offer).await?;
                link.stream
                    .connect(&self.client, &link.device.url, &info)
                    .await
            })
            .await;
            if !matches!(switched, Ok(Ok(()))) {
                link.stream.fallback("已使用兼容模式", false);
            }
        }
        if let Some(reply) = link.stream.send(r).await {
            return reply;
        }
        let reply = self.legacy(link, label, r).await?;
        if r.action == "open" {
            link.stream.enable(reply["v3"] == true);
        }
        Ok(reply)
    }
    async fn legacy(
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
    #[serde(default)]
    background: bool,
    #[serde(default)]
    finish: bool,
}
pub async fn key(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(req): Json<Device>,
) -> Result<Json<Value>, StatusCode> {
    if caller.is_remote {
        return Err(StatusCode::FORBIDDEN);
    }
    if req.background {
        match ctx.viewer.mcp(&ctx, &req.device, req.finish).await {
            Ok(Some(reply)) => return Ok(Json(reply)),
            Ok(None) => {}
            Err(reason) => return Ok(Json(json!({"ok":false,"error":reason}))),
        }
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
                        return Ok(Json(
                            json!({"ok":true,"session":grant,"v3":link.stream.active()}),
                        ));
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
    if !matches!(
        r.action.as_str(),
        "open"
            | "attach"
            | "detach"
            | "frame"
            | "input"
            | "take"
            | "pause"
            | "release"
            | "resume"
            | "stop"
            | "lan"
            | "relay"
    ) {
        return Err("未知观屏请求");
    }
    if ui.is_nil() {
        return Err("窗口标识无效");
    }
    let detach = r.action == "detach";
    let stop = r.action == "stop" || detach;
    let opening = matches!(r.action.as_str(), "open" | "attach");
    let _guard = if opening || stop {
        Some(viewer.opening.lock().await)
    } else {
        None
    };
    if !stop && !visible(ctx) {
        if r.action == "attach" {
            return Ok(json!({"ok":true,"attached":false}));
        }
        if r.action == "frame" {
            // Native minimization can precede the WebView visibility event.
            // A hidden preview is a normal detach, not a failed connection.
            return Ok(json!({"ok":true,"hidden":true}));
        }
        return Err("窗口已隐藏，已停止预览");
    }
    let link = {
        let mut slot = viewer.current.lock();
        if opening {
            let device = paired(&id).ok_or("设备未配对或地址无效")?;
            if let Some(old) = slot.as_mut().filter(|old| old.alive()) {
                if old.background && old.ui.is_nil() && old.matches(&device) {
                    old.ui = ui;
                    return Ok(json!({"ok":true,"attached":true}));
                }
                return Err("请先结束上一个观屏会话");
            }
            if r.action == "attach" {
                return Ok(json!({"ok":true,"attached":false}));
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
        if r.action == "frame" {
            r.width = r.width.min(current.frame_limit);
        } else if current.missed != 0 && matches!(r.action.as_str(), "input" | "take" | "resume") {
            return Err("正在恢复画面，请等待新帧");
        }
        if matches!(r.action.as_str(), "take" | "pause" | "release" | "resume") {
            if current.changing {
                return Err("正在交接控制权");
            }
            current.grant = None;
            current.changing = true;
        }
        if detach && current.background && !current.changing {
            current.detach();
            return Ok(json!({"ok":true,"phase":"ended"}));
        }
        if detach {
            r.action = "stop".into();
        } else if stop && current.background {
            r.action = "user-stop".into();
        }
        let link = current.clone();
        if stop {
            *slot = None;
        }
        link
    };
    if matches!(r.action.as_str(), "lan" | "relay") {
        if link.changing || link.paused {
            return Err("请在观屏时切换线路");
        }
        let mut result = link.stream.choose(&r.action, false).await?;
        result["ok"] = json!(true);
        return Ok(result);
    }
    r.id = link.session;
    let label = ctx.state.config.read().device_id.clone();
    r.proof = None;
    if r.action == "open" {
        viewer.proof(&link, &label, &mut r).await?;
    }
    let started = Instant::now();
    let response = if r.action == "user-stop" {
        viewer.legacy(&link, &label, &r).await
    } else {
        viewer.send(&link, &label, &r).await
    };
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
    if r.action == "frame" {
        current.frame_result(&mut reply, started.elapsed())?;
    }
    current.update(&mut reply);
    current.stream.decorate(&mut reply);
    Ok(reply)
}

fn selected(ctx: &ServerCtx, id: &str) -> Option<Link> {
    if !visible(ctx) {
        return None;
    }
    let pair = paired(id)?;
    ctx.viewer
        .current
        .lock()
        .as_ref()
        .filter(|c| c.matches(&pair))
        .cloned()
}

pub async fn route(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(req): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    if caller.is_remote {
        return Err(StatusCode::FORBIDDEN);
    }
    let id = req["device"].as_str().unwrap_or_default();
    let mode = req["route"].as_str().unwrap_or("status");
    let Some(link) = selected(&ctx, id) else {
        return Ok(Json(json!({"ok":false,"error":"请先开启观屏"})));
    };
    if mode != "status" && !matches!(link.key(), Ok(Some(_))) {
        return Ok(Json(
            json!({"ok":false,"error":"仅在 AI 已获准操作时可以切换线路"}),
        ));
    }
    Ok(Json(match link.stream.choose(mode, true).await {
        Ok(data) => json!({"ok":true,"route":data}),
        Err(e) => json!({"ok":false,"error":e}),
    }))
}
pub async fn ai(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(mut req): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    if caller.is_remote {
        return Err(StatusCode::FORBIDDEN);
    }
    let Some(link) = selected(&ctx, req["device"].as_str().unwrap_or_default()) else {
        return Err(StatusCode::CONFLICT);
    };
    let rpc = req["rpc"].take();
    if !matches!(link.key(),Ok(Some(key)) if rpc["lingkong_session"]==key.to_string())
        || rpc["method"] != "tools/call"
    {
        return Err(StatusCode::CONFLICT);
    }
    Ok(Json(match link.stream.ai_call(&rpc).await {
        Ok(reply) => reply,
        Err(error) => {
            json!({"jsonrpc":"2.0","id":rpc["id"],"result":{"isError":true,"content":[{"type":"text","text":error}]}})
        }
    }))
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
    fn late_video_discards_grant_and_backs_off_without_replaying_input() {
        let mut link = fixture();
        let mut image =
            json!({"revision":1,"phase":"watching","image":"test","ai_key":Uuid::new_v4()});
        link.update(&mut image.clone());
        assert!(link.key().unwrap().is_some());
        link.frame_result(&mut image, Duration::from_millis(1840))
            .unwrap();
        assert_eq!(image, json!({"ok":true,"recovering":true}));
        assert!(link.key().unwrap().is_none());
        assert_eq!(link.frame_limit, 640);
        let mut fresh =
            json!({"revision":1,"phase":"watching","image":"new","ai_key":Uuid::new_v4()});
        link.frame_result(&mut fresh, Duration::from_millis(90))
            .unwrap();
        link.update(&mut fresh);
        assert_eq!(link.frame_limit, 720);
        assert!(link.key().unwrap().is_some());
        link.frame_result(&mut fresh, Duration::from_secs(2))
            .unwrap();
        assert!(
            link.frame_result(&mut fresh, Duration::from_secs(2))
                .is_err()
        );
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
    fn detached_preview_drops_grants_and_transport_but_not_session_or_pause() {
        let mut l = fixture();
        l.background = true;
        let session = l.session;
        l.update(
            &mut json!({"revision":1,"phase":"watching","ai_key":Uuid::new_v4(),"image":"frame"}),
        );
        assert!(l.key().unwrap().is_some());
        l.detach();
        assert!(l.ui.is_nil() && l.key().unwrap().is_none() && l.last_frame.is_none());
        assert_eq!(l.session, session);
        l.last_contact -= super::super::share::LEASE + Duration::from_secs(1);
        assert!(l.alive());
        l.update(&mut json!({"revision":2,"phase":"manual"}));
        l.detach();
        assert!(l.key().is_err());
        l.last_contact -= super::super::share::MCP_LEASE;
        assert!(!l.alive());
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
