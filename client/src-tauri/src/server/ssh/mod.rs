//! Tauri window and local MCP authorization for the shared SSH service.
use super::{CallerContext, ServerCtx};
use axum::{Extension, Json, extract::State};
pub use lingkong_session::Service;
use lingkong_session::{AiRequest, BUSY, Request};
use serde_json::{Value, json};
use tauri::{Manager, WebviewWindow};

#[tauri::command]
pub async fn ssh_control(
    window: WebviewWindow,
    app: tauri::AppHandle,
    request: Request,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("仅主窗口可以管理 SSH。".into());
    }
    let ctx = app.try_state::<ServerCtx>().ok_or("桌面端尚未就绪。")?;
    // Do not hold the session lock while waiting for UI thread operations.
    if request.needs_focus()
        && (!window.is_visible().unwrap_or(false) || !window.is_focused().unwrap_or(false))
    {
        return Err("请在本机前台窗口操作 SSH。".into());
    }
    ctx.ssh.control(request, || {
        let guard = ctx
            .host
            .operation
            .clone()
            .try_lock_owned()
            .map_err(|_| BUSY)?;
        if ctx.host.session.lock().is_some()
            || ctx.state.is_synthetic_busy()
            || ctx.state.is_active_fast()
        {
            return Err(BUSY);
        }
        Ok(guard)
    })
}

// This route is behind local bearer authentication. Remote desktop PINs,
// paired devices and HTTP relays cannot operate the SSH client.
pub async fn ai(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(req): Json<AiRequest>,
) -> Json<Value> {
    if caller.is_remote {
        return Json(json!({"ok":false,"error":"仅限本机 SSH 助手。"}));
    }
    Json(ctx.ssh.request(req).await)
}
