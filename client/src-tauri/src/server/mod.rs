pub mod dispatcher;
mod focus;
mod installation;
pub use installation::InstallGuard;
mod controller;
pub mod mcp_schema;
pub mod relay_setup;
pub mod share;
mod sharing_api;
pub mod ssh;
mod v3;
mod viewer;

use axum::{
    Extension, Json, Router,
    extract::{ConnectInfo, Query, Request, State},
    http::{HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Manager};
use tower_http::cors::CorsLayer;
use uuid::Uuid;

use lingkong_core::config::{
    DAEMON_PORT, RemoteDevice, build_relay_device_url, detect_lan_ipv4, generate_remote_token,
    load_device_roster, normalize_device_code, parse_pair_string, save_device_roster,
};
use lingkong_core::dpi::list_monitors;
use lingkong_core::state::{HudEvent, LingKongState};

use crate::win_overlay::set_overlay_capture_visibility;

use self::dispatcher::execute_tool;
use self::mcp_schema::mcp_tools_schema;

#[derive(Clone)]
pub struct ServerCtx {
    pub state: Arc<LingKongState>,
    pub app: AppHandle,
    pub auth_token: Arc<String>,
    pub host: Arc<share::Host>,
    pub viewer: Arc<viewer::Viewer>,
    pub ssh: ssh::Service,
    mutations: Arc<tokio::sync::RwLock<()>>,
}

impl ServerCtx {
    fn control_active(&self) -> bool {
        self.state.is_active_fast() || self.state.is_synthetic_busy() || self.viewer.has_session()
    }

    /// Advisory UI status only. Installation must acquire and retain begin_exclusive_change().
    pub fn updates_busy(&self) -> bool {
        self.control_active()
            || self.host.session.try_lock().is_none_or(|s| s.is_some())
            || self.host.operation.try_lock().is_err()
            || self.host.capture.try_lock().is_err()
            || self.mutations.try_write().is_err()
    }

    pub fn begin_exclusive_change(&self) -> Result<InstallGuard, &'static str> {
        InstallGuard::acquire(&self.mutations, &self.host, || self.control_active())
    }
}

#[derive(Debug, Clone)]
pub struct CallerContext {
    pub is_remote: bool,
    pub via_relay: bool,
    pub caller_label: String,
}

impl Default for CallerContext {
    fn default() -> Self {
        Self {
            is_remote: false,
            via_relay: false,
            caller_label: "本机".into(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ToolCallEnvelope {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
    pub lingkong_session: Option<String>,
}

async fn require_bearer_auth(
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    State(ctx): State<ServerCtx>,
    mut req: Request,
    next: Next,
) -> impl IntoResponse {
    let auth_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let caller_hdr = req
        .headers()
        .get("x-lingkong-caller")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let via_relay = req.headers().get("x-lingkong-via-relay").is_some();
    let is_loopback = peer_addr.ip().is_loopback() && !via_relay;
    let cfg = ctx.state.config.read().clone();
    let expected_local = format!("Bearer {}", ctx.auth_token);

    if is_loopback && auth_header.as_deref() == Some(expected_local.as_str()) {
        req.extensions_mut().insert(CallerContext {
            is_remote: false,
            via_relay: false,
            caller_label: "本机".into(),
        });
        return next.run(req).await;
    }

    // Remote caller (LAN or via Cloud Relay): accepts either 6-digit temporary PIN or remote_token!
    let remote_allowed = if via_relay {
        cfg.relay_enabled
    } else {
        cfg.remote_access_enabled
    };
    if !remote_allowed {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "ok": false,
                "error": "Forbidden: 该设备未开启「允许其他设备远程接管 / 公网中继」开关"
            })),
        )
            .into_response();
    }

    let provided_secret = auth_header
        .as_deref()
        .and_then(|h| h.strip_prefix("Bearer "))
        .unwrap_or("");
    if ctx.state.verify_remote_secret(provided_secret) {
        let label = caller_hdr.unwrap_or_else(|| peer_addr.ip().to_string());
        req.extensions_mut().insert(CallerContext {
            is_remote: true,
            via_relay,
            caller_label: label,
        });
        return next.run(req).await;
    }

    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "ok": false,
            "error": "Unauthorized: 缺少或无效的 LingKong Bearer 鉴权密钥"
        })),
    )
        .into_response()
}

async fn api_ping(State(ctx): State<ServerCtx>) -> impl IntoResponse {
    let cfg = ctx.state.config.read().clone();
    Json(json!({
        "status": "ok",
        "service": "lingkong",
        "version": env!("CARGO_PKG_VERSION"),
        "device_name": cfg.device_name,
        "ssh_ai": true,
        "remote_access_enabled": cfg.remote_access_enabled,
        "remote_read_only": cfg.remote_read_only,
    }))
}

async fn api_health(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
) -> impl IntoResponse {
    if caller.is_remote {
        return Json(
            json!({"status":"ok","service":"lingkong","version":env!("CARGO_PKG_VERSION")}),
        );
    }
    let mcp_exe_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("lingkong-mcp.exe")))
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|| "lingkong-mcp.exe".to_string());

    Json(json!({
        "status": "ok",
        "service": "lingkong",
        "version": env!("CARGO_PKG_VERSION"),
        "mcp_exe_path": mcp_exe_path,
        "host_sharing": ctx.host.session.lock().is_some(),
        "snapshot": ctx.state.snapshot(),
    }))
}

async fn api_tools_schema() -> impl IntoResponse {
    Json(json!({ "tools": mcp_tools_schema() }))
}

async fn api_tool_call(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(req): Json<ToolCallEnvelope>,
) -> impl IntoResponse {
    let resp = execute_tool(
        &ctx,
        &caller,
        &req.name,
        req.arguments,
        req.lingkong_session.as_deref(),
    )
    .await;
    Json(resp)
}

async fn api_monitors() -> impl IntoResponse {
    let mons = list_monitors().unwrap_or_default();
    Json(json!({ "monitors": mons }))
}

#[derive(Deserialize)]
struct ConfigPatch {
    glow_intensity: Option<f32>,
    hud_full: Option<bool>,
    hud_keys: Option<bool>,
    human_yield_enabled: Option<bool>,
    privacy_shield_enabled: Option<bool>,
    flight_recorder_enabled: Option<bool>,
    exclude_hud_from_capture: Option<bool>,
    remote_access_enabled: Option<bool>,
    remote_read_only: Option<bool>,
    trusted_controller: Option<String>,
    device_name: Option<String>,
    relay_enabled: Option<bool>,
    relay_url: Option<String>,
}

async fn api_update_config(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(patch): Json<ConfigPatch>,
) -> impl IntoResponse {
    if caller.is_remote {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "安全策略：禁止远程端修改本机配置" })),
        )
            .into_response();
    }
    if let Some(code) = &patch.trusted_controller {
        if !code.is_empty()
            && controller::parse(code).is_none_or(|(id, _)| id == ctx.state.config.read().device_id)
        {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok":false,"error":"请填写另一台主控机的完整信任码"})),
            )
                .into_response();
        }
    }
    let changed_controller = patch.trusted_controller.is_some();
    if patch.remote_access_enabled == Some(false)
        || patch.relay_enabled == Some(false)
        || patch.relay_url.is_some()
        || patch.remote_read_only.is_some()
    {
        share::end(&ctx, "共享设置已更新，请重新授权");
    }
    if ctx
        .state
        .update_config(|cfg| {
            if let Some(v) = patch.hud_full {
                cfg.hud_full = v;
            }
            if let Some(v) = patch.hud_keys {
                cfg.hud_keys = v;
            }
            if let Some(v) = patch.exclude_hud_from_capture {
                cfg.exclude_hud_from_capture = v;
            }
            if let Some(v) = patch.glow_intensity {
                cfg.glow_intensity = v.clamp(0.15, 1.0);
            }
            if let Some(v) = patch.human_yield_enabled {
                cfg.human_yield_enabled = v;
            }
            if let Some(v) = patch.privacy_shield_enabled {
                cfg.privacy_shield_enabled = v;
            }
            if let Some(v) = patch.flight_recorder_enabled {
                cfg.flight_recorder_enabled = v;
            }
            if let Some(v) = patch.remote_access_enabled {
                cfg.remote_access_enabled = v;
            }
            if let Some(v) = patch.remote_read_only {
                cfg.remote_read_only = v;
            }
            if let Some(code) = patch.trusted_controller {
                cfg.trusted_controller = code;
            }
            if let Some(name) = patch.device_name {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    cfg.device_name = trimmed.to_string();
                }
            }
            if patch.relay_enabled.is_some() || patch.relay_url.is_some() {
                cfg.relay_setup_pending = false;
            }
            if let Some(v) = patch.relay_enabled {
                cfg.relay_enabled = v;
            }
            if let Some(url) = patch.relay_url {
                let trimmed = url.trim().trim_end_matches('/');
                cfg.relay_url = trimmed.to_string();
            }
            if cfg.relay_url.is_empty() {
                cfg.relay_enabled = false;
            }
        })
        .is_err()
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "ok":false, "error":"未保存更改，请检查原有配置、磁盘空间和写入权限。"
            })),
        )
            .into_response();
    }

    if changed_controller {
        ctx.host.approval.clear();
        share::end(&ctx, "免确认主控已变更");
        ctx.host
            .suspended
            .store(false, std::sync::atomic::Ordering::Release);
    }
    if let Some(excl) = patch.exclude_hud_from_capture {
        if let Some(overlay_win) = ctx.app.get_webview_window("overlay") {
            let _ = set_overlay_capture_visibility(&overlay_win, excl);
        }
    }
    let snap = ctx.state.snapshot();
    let _ = ctx.state.events_tx.send(HudEvent::SessionChanged {
        snapshot: snap.clone(),
    });
    Json(json!({ "ok": true, "snapshot": snap })).into_response()
}

fn build_remote_info_json(ctx: &ServerCtx) -> Value {
    let cfg = ctx.state.config.read().clone();
    let lan_ip = detect_lan_ipv4();
    let endpoint = format!("http://{}:{}", lan_ip, DAEMON_PORT);
    let pair_string = format!(
        "lingkong://{}|{}|{}",
        endpoint, cfg.remote_token, cfg.device_name
    );
    let (relay_endpoint, relay_pair_string) = if cfg.relay_url.trim().is_empty() {
        (String::new(), String::new())
    } else {
        let url = build_relay_device_url(&cfg.relay_url, &cfg.device_id);
        let pair = format!(
            "lingkong://{}|{}|{}",
            url, cfg.remote_token, cfg.device_name
        );
        (url, pair)
    };
    json!({
        "ok": true,
        "remote_access_enabled": cfg.remote_access_enabled,
        "remote_read_only": cfg.remote_read_only,
        "device_name": cfg.device_name,
        "device_id": cfg.device_id,
        "temp_pin": ctx.state.temp_pin(),
        "controller_code": controller::public_code(&cfg.device_id),
        "trusted_controller_id": controller::parse(&cfg.trusted_controller).map(|(id,_)|id),
        "lan_ip": lan_ip,
        "port": DAEMON_PORT,
        "endpoint": endpoint,
        "remote_token": cfg.remote_token,
        "pair_string": pair_string,
        "relay_enabled": cfg.relay_enabled,
        "relay_url": cfg.relay_url,
        "relay_setup_pending": cfg.needs_relay_setup(),
        "relay_connected": ctx.state.is_relay_connected(),
        "relay_endpoint": relay_endpoint,
        "relay_pair_string": relay_pair_string,
    })
}

async fn api_remote_info(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
) -> impl IntoResponse {
    if caller.is_remote {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "仅本机可查看远程配对密钥" })),
        )
            .into_response();
    }
    Json(build_remote_info_json(&ctx)).into_response()
}

async fn api_remote_reset_token(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
) -> impl IntoResponse {
    if caller.is_remote {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "仅本机可重置远程密钥" })),
        )
            .into_response();
    }
    share::end(&ctx, "远程密钥已重置");
    {
        let mut cfg = ctx.state.config.write();
        cfg.remote_token = generate_remote_token();
        cfg.trusted_controller.clear();
    }
    ctx.host.approval.clear();
    ctx.state.persist_settings();
    Json(build_remote_info_json(&ctx)).into_response()
}

async fn api_remote_refresh_pin(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
) -> impl IntoResponse {
    if caller.is_remote {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "仅本机可刷新临时验证码" })),
        )
            .into_response();
    }
    share::end(&ctx, "临时验证码已更新");
    let _ = ctx.state.refresh_temp_pin();
    let snap = ctx.state.snapshot();
    let _ = ctx
        .state
        .events_tx
        .send(HudEvent::SessionChanged { snapshot: snap });
    Json(build_remote_info_json(&ctx)).into_response()
}

fn public_roster(r: &lingkong_core::config::DeviceRoster) -> Value {
    json!({"active_device_id":r.active_device_id,
        "devices":r.devices.iter().map(|d|json!({"id":d.id,"name":d.name})).collect::<Vec<_>>()})
}

async fn api_list_devices(Extension(caller): Extension<CallerContext>) -> impl IntoResponse {
    if caller.is_remote {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "仅本机可访问设备簿" })),
        )
            .into_response();
    }
    let roster = load_device_roster();
    Json(json!({ "ok": true, "roster": public_roster(&roster) })).into_response()
}

#[derive(Deserialize)]
struct DeviceMutation {
    action: String,
    device_id: Option<String>,
    device_code: Option<String>,
    pin: Option<String>,
    name: Option<String>,
    url: Option<String>,
    token: Option<String>,
    note: Option<String>,
    pair_string: Option<String>,
    set_active: Option<bool>,
}

async fn api_manage_devices(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(req): Json<DeviceMutation>,
) -> impl IntoResponse {
    if caller.is_remote {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "仅本机可管理设备簿" })),
        )
            .into_response();
    }

    let mut roster = load_device_roster();
    match req.action.as_str() {
        "add" | "connect" => {
            let (url, token, name, default_id) = if let Some(pair) = req.pair_string.as_deref() {
                match parse_pair_string(pair) {
                    Ok((u, t, n)) => (u, t, n, None),
                    Err(e) => {
                        return Json(json!({ "ok": false, "error": e.to_string() }))
                            .into_response();
                    }
                }
            } else if let Some(raw_code) =
                req.device_code.as_deref().filter(|s| !s.trim().is_empty())
            {
                let code = normalize_device_code(raw_code);
                let pin = req.pin.or(req.token).unwrap_or_default().trim().to_string();
                if pin.is_empty() {
                    return Json(
                        json!({ "ok": false, "error": "请输入对方的 6 位数字临时验证码" }),
                    )
                    .into_response();
                }
                let relay_url = ctx.state.config.read().relay_url.clone();
                if relay_url.trim().is_empty() {
                    return Json(json!({
                        "ok": false,
                        "error": "请先在「系统设置 → 中继与连接」中填写中继地址"
                    }))
                    .into_response();
                }
                let u = build_relay_device_url(&relay_url, &code);
                let n = req
                    .name
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| code.clone());
                (u, pin, n, Some(code))
            } else {
                let u = req
                    .url
                    .unwrap_or_default()
                    .trim()
                    .trim_end_matches('/')
                    .to_string();
                let t = req.token.unwrap_or_default().trim().to_string();
                let n = req.name.unwrap_or_else(|| u.clone()).trim().to_string();
                if u.is_empty() || t.is_empty() {
                    return Json(
                        json!({ "ok": false, "error": "请输入识别码+验证码，或设备地址+密钥" }),
                    )
                    .into_response();
                }
                (u, t, n, None)
            };

            let id = req
                .device_id
                .filter(|s| !s.trim().is_empty())
                .or(default_id)
                .unwrap_or_else(|| format!("dev-{}", &Uuid::new_v4().simple().to_string()[..8]));

            if !viewer::valid_url(&url)
                || id.eq_ignore_ascii_case("local")
                || id == "本机"
                || id == token
                || token.is_empty()
            {
                return Json(json!({"ok":false,"error":"请检查设备地址、ID 和配对凭据"}))
                    .into_response();
            }
            if req.action == "connect" {
                let test = ctx
                    .viewer
                    .client
                    .get(format!("{}/api/health", url.trim_end_matches('/')))
                    .bearer_auth(&token)
                    .send()
                    .await;
                let Ok(resp) = test else {
                    return Json(json!({"ok":false,"error":"无法连接被控端"})).into_response();
                };
                if !resp.status().is_success()
                    || resp.json::<Value>().await.unwrap_or_default()["service"] != "lingkong"
                {
                    return Json(
                        json!({"ok":false,"error":"设备验证失败，请检查验证码、权限及设备状态"}),
                    )
                    .into_response();
                }
                roster = load_device_roster();
            }
            roster.devices.retain(|d| d.id != id && d.url != url);
            roster.devices.push(RemoteDevice {
                id: id.clone(),
                name,
                url,
                token,
                note: req.note.unwrap_or_default(),
            });
            if req.action == "connect" || req.set_active.unwrap_or(false) {
                roster.active_device_id = id.clone();
            }
            if save_device_roster(&roster).is_err() {
                return Json(json!({"ok":false,"error":"无法保存设备列表"})).into_response();
            }
            Json(json!({ "ok": true, "device_id": id, "roster": public_roster(&roster) }))
                .into_response()
        }
        "remove" => {
            let target = req.device_id.unwrap_or_default();
            roster
                .devices
                .retain(|d| d.id != target && d.name != target);
            if roster.active_device_id == target {
                roster.active_device_id = "local".into();
            }
            if save_device_roster(&roster).is_err() {
                return Json(json!({"ok":false,"error":"无法保存设备列表"})).into_response();
            }
            Json(json!({ "ok": true, "roster": public_roster(&roster) })).into_response()
        }
        "use" => {
            let target = req.device_id.unwrap_or_else(|| "local".into());
            if target != "local" && !roster.devices.iter().any(|d| d.id == target) {
                return Json(json!({ "ok": false, "error": format!("未找到设备 ID: {}", target) }))
                    .into_response();
            }
            roster.active_device_id = target;
            if save_device_roster(&roster).is_err() {
                return Json(json!({"ok":false,"error":"无法保存设备列表"})).into_response();
            }
            Json(json!({ "ok": true, "roster": public_roster(&roster) })).into_response()
        }
        "ping" => {
            let target_id = req.device_id.unwrap_or_default();
            let Some(dev) = roster.devices.iter().find(|d| d.id == target_id).cloned() else {
                return Json(json!({ "ok": false, "error": "未找到目标设备" })).into_response();
            };
            let client = &ctx.viewer.client;
            let t0 = Instant::now();
            match client
                .get(format!("{}/api/health", dev.url))
                .bearer_auth(&dev.token)
                .send()
                .await
            {
                Ok(resp) => {
                    let ms = t0.elapsed().as_millis();
                    let status = resp.status().as_u16();

                    Json(json!({
                        "ok": status == 200,
                        "status_code": status,
                        "latency_ms": ms,

                    }))
                    .into_response()
                }
                Err(_) => Json(json!({
                    "ok": false,
                    "error": "无法连接被控端"
                }))
                .into_response(),
            }
        }
        other => {
            Json(json!({ "ok": false, "error": format!("未知操作: {}", other) })).into_response()
        }
    }
}

async fn api_shutdown(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
) -> impl IntoResponse {
    if caller.is_remote {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "安全策略：禁止远程关闭守护进程" })),
        )
            .into_response();
    }
    let app = ctx.app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        app.exit(0);
    });
    Json(json!({ "ok": true, "message": "守护进程即将退出" })).into_response()
}

#[derive(Deserialize)]
struct FrameQuery {
    path: String,
}

async fn api_read_frame(
    Extension(caller): Extension<CallerContext>,
    Query(q): Query<FrameQuery>,
) -> impl IntoResponse {
    if caller.is_remote {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "仅本机可读取本地归档文件" })),
        )
            .into_response();
    }
    use base64::Engine;
    match std::fs::read(&q.path) {
        Ok(bytes) => {
            let mime = if q.path.ends_with(".png") {
                "image/png"
            } else {
                "image/webp"
            };
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Json(json!({ "ok": true, "mime_type": mime, "base64_data": b64 })).into_response()
        }
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn mcp_http_handler(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(rpc): Json<Value>,
) -> impl IntoResponse {
    let id = rpc.get("id").cloned();
    let method = rpc.get("method").and_then(Value::as_str).unwrap_or("");
    let params = rpc.get("params").cloned().unwrap_or_else(|| json!({}));

    if method.starts_with("notifications/") {
        return StatusCode::ACCEPTED.into_response();
    }

    let result_val = match method {
        "initialize" => json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {
                "tools": { "listChanged": false }
            },
            "serverInfo": {
                "name": "lingkong",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": mcp_tools_schema() }),
        "tools/call" => {
            let t_name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let t_args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let res = execute_tool(
                &ctx,
                &caller,
                t_name,
                t_args,
                rpc["lingkong_session"].as_str(),
            )
            .await;
            let mut content = vec![json!({
                "type": "text",
                "text": format!("{}\n{}", res.text, serde_json::to_string_pretty(&res.data).unwrap_or_default())
            })];
            if let (Some(b64), Some(mime)) = (res.image_base64, res.image_mime) {
                content.push(json!({
                    "type": "image",
                    "data": b64,
                    "mimeType": mime
                }));
            }
            json!({
                "content": content,
                "isError": res.is_error
            })
        }
        _ => {
            return Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {}", method) }
            }))
            .into_response();
        }
    };

    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result_val
    }))
    .into_response()
}

pub fn spawn_http_daemon(
    state: Arc<LingKongState>,
    app: AppHandle,
    auth_token: Arc<String>,
    port: u16,
) {
    let ctx = ServerCtx {
        state,
        app,
        auth_token,
        host: Arc::default(),
        viewer: Arc::new(viewer::Viewer::new()),
        ssh: ssh::Service::new(lingkong_core::config::app_data_dir()),
        mutations: Arc::default(),
    };
    ctx.app.manage(ctx.clone());
    share::watchdog(ctx.clone());

    let allowed_origins = [
        HeaderValue::from_static("http://tauri.localhost"),
        HeaderValue::from_static("https://tauri.localhost"),
        HeaderValue::from_static("tauri://localhost"),
        HeaderValue::from_static("http://localhost:1420"),
        HeaderValue::from_static("http://127.0.0.1:1420"),
    ];
    let cors = CorsLayer::new()
        .allow_origin(allowed_origins)
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("x-lingkong-caller"),
        ]);

    tauri::async_runtime::spawn(async move {
        let protected = Router::new()
            .route("/api/health", get(api_health))
            .route("/api/ssh/ai", post(ssh::ai))
            .route("/api/ai-focus", get(focus::recent).post(focus::report))
            .route("/api/view", post(viewer::proxy))
            .route("/api/view-key", post(viewer::key))
            .route("/api/view-route", post(viewer::route))
            .route("/api/view-mcp", post(viewer::ai))
            .route("/api/share", post(sharing_api::receive))
            .route("/api/monitors", get(api_monitors))
            .route("/api/tools", get(api_tools_schema))
            .route("/api/call", post(api_tool_call))
            .route("/api/config", post(api_update_config))
            .route("/api/remote/info", get(api_remote_info))
            .route("/api/remote/reset-token", post(api_remote_reset_token))
            .route("/api/remote/refresh-pin", post(api_remote_refresh_pin))
            .route(
                "/api/devices",
                get(api_list_devices).post(api_manage_devices),
            )
            .route("/api/shutdown", post(api_shutdown))
            .route("/api/frame", get(api_read_frame))
            .route("/mcp", post(mcp_http_handler))
            .layer(middleware::from_fn_with_state(
                ctx.mutations.clone(),
                installation::permit_request,
            ))
            .layer(middleware::from_fn_with_state(
                ctx.clone(),
                require_bearer_auth,
            ));

        let router = Router::new()
            .route("/api/ping", get(api_ping))
            .route("/api/v3/probe", get(v3::probe))
            .route("/api/v3/ws/{lane}", get(v3::direct))
            .merge(protected)
            .layer(cors)
            .with_state(ctx);

        // Bind 0.0.0.0 so toggling remote_access_enabled takes effect instantaneously without restart.
        // A negotiated v3 link is scoped to one approved session, independent of LAN pairing.
        let addr = SocketAddr::from(([0, 0, 0, 0], port));
        match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => {
                tracing::info!("LingKong daemon listening on http://{}", addr);
                let _ = axum::serve(
                    listener,
                    router.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await;
            }
            Err(e) => {
                tracing::error!("Failed to bind 0.0.0.0:{}: {}", port, e);
            }
        }
    });
}
