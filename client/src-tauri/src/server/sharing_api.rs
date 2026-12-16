//! Host side of an attended session. No command received here is an unrestricted tool call.
use super::{
    CallerContext, ServerCtx, dispatcher,
    share::{self, Phase, Screen, Session, require_session},
};
use axum::{Extension, Json, extract::State, http::StatusCode};
use lingkong_core::{
    capture::capture_preview_sync,
    dpi::{MonitorInfo, list_monitors},
    state::TakeoverMode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Instant;
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: Uuid,
    pub action: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub monitor: usize,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub frame: u64,
    #[serde(default)]
    pub sequence: u64,
    pub input: Option<Gesture>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Gesture {
    kind: String,
    x: Option<f64>,
    y: Option<f64>,
    end_x: Option<f64>,
    end_y: Option<f64>,
    delta: Option<i32>,
    button: Option<String>,
    text: Option<String>,
    keys: Option<Vec<String>>,
}
impl From<&MonitorInfo> for Screen {
    fn from(m: &MonitorInfo) -> Self {
        Self {
            monitor: m.index,
            left: m.x,
            top: m.y,
            width: m.width,
            height: m.height,
        }
    }
}
fn valid_keys(keys: &[String]) -> bool {
    let navigation = |k: &str| {
        matches!(
            k,
            "enter"
                | "space"
                | "backspace"
                | "delete"
                | "up"
                | "down"
                | "left"
                | "right"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "tab"
        )
    };
    match keys {
        [key] => navigation(key),
        [modifier, key] if modifier == "shift" => navigation(key),
        [modifier, key] if modifier == "ctrl" => {
            matches!(&key[..], "a" | "c" | "v" | "x" | "z" | "y" | "f" | "s")
        }
        _ => false,
    }
}
impl Gesture {
    fn command(&self, screen: Screen) -> Result<(&'static str, Value), &'static str> {
        match self.kind.as_str() {
            "text" => {
                let text = self.text.as_deref().ok_or("缺少输入内容")?;
                if text.is_empty()
                    || text.chars().count() > 256
                    || text.chars().any(|c| c.is_control() && c != '\n')
                {
                    return Err("文本长度或字符不受支持");
                }
                Ok(("cua_keyboard_action", json!({"action":"type","text":text})))
            }
            "key" => {
                let keys = self
                    .keys
                    .as_ref()
                    .filter(|v| valid_keys(v))
                    .ok_or("仅允许导航和编辑快捷键")?;
                Ok((
                    "cua_keyboard_action",
                    json!({"action":"hotkey","keys":keys}),
                ))
            }
            kind => {
                let (x, y) = screen.point(self.x, self.y)?;
                let mut args = json!({"action":kind,"x":x,"y":y,"coord_space":"screen","monitor":screen.monitor,"smooth":false});
                match kind {
                    "move" | "double_click" => {}
                    "click" => {
                        args["action"] = json!(match self.button.as_deref() {
                            Some("right") => "right_click",
                            Some("middle") => "middle_click",
                            Some("left") | None => "click",
                            _ => return Err("不支持的按钮"),
                        })
                    }
                    "scroll" => {
                        let delta = self
                            .delta
                            .filter(|d| matches!(d, -120 | 120))
                            .ok_or("无效的滚轮步长")?;
                        args["scroll_delta"] = json!(delta / 120);
                    }
                    "drag" => {
                        let (ex, ey) = screen.point(self.end_x, self.end_y)?;
                        args["end_x"] = json!(ex);
                        args["end_y"] = json!(ey);
                    }
                    _ => return Err("不支持的手势"),
                }
                Ok(("cua_mouse_action", args))
            }
        }
    }
}

pub async fn receive(
    State(ctx): State<ServerCtx>,
    Extension(caller): Extension<CallerContext>,
    Json(r): Json<Request>,
) -> Result<Json<Value>, StatusCode> {
    if !caller.is_remote {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(Json(handle(&ctx, &caller, r).await.unwrap_or_else(
        |reason| json!({"ok":false,"error":reason}),
    )))
}
async fn handle(
    ctx: &ServerCtx,
    caller: &CallerContext,
    r: Request,
) -> Result<Value, &'static str> {
    let host = &ctx.host;
    let readonly = ctx.state.config.read().remote_read_only;
    match r.action.as_str() {
        "open" => {
            let _guard = host
                .operation
                .try_lock()
                .map_err(|_| "被控端正在执行其他操作")?;
            let reply = {
                let mut slot = host.session.lock();
                if slot.is_some() {
                    return Err("被控端已有共享会话，请稍后重试");
                }
                let label = caller
                    .caller_label
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    .take(32)
                    .collect();
                slot.insert(Session::new(r.id, label, readonly)).response()
            };
            share::notify(ctx);
            Ok(reply)
        }
        "stop" => {
            share::end_if(ctx, "主控端结束共享", |s| s.id == r.id);
            Ok(json!({"ok":true,"phase":"ended"}))
        }
        "frame" => {
            let _guard = host
                .capture
                .clone()
                .try_lock_owned()
                .map_err(|_| "正在刷新画面")?;
            let taken = Instant::now();
            let revision = {
                let mut slot = host.session.lock();
                let s = require_session(&mut slot, r.id)?;
                let previous = s.revision;
                s.update(taken, readonly);
                if s.revision != previous {
                    ctx.state.cancel_inputs();
                }
                s.updated = taken;
                if s.phase == Phase::Pending {
                    return Ok(s.response());
                }
                s.revision
            };
            let st = ctx.state.clone();
            let monitor = r.monitor;
            let width = r.width.clamp(640, 1600);
            let (shot, count) = tokio::task::spawn_blocking(move || {
                let _guard = _guard;
                let monitors = list_monitors()?;
                let shot = capture_preview_sync(&st, monitor, width)?;
                Ok::<_, anyhow::Error>((shot, monitors.len()))
            })
            .await
            .map_err(|_| "无法获取桌面")?
            .map_err(|_| "无法获取该显示器，请检查桌面或重新连接")?;
            let mut slot = host.session.lock();
            let s = require_session(&mut slot, r.id)?;
            if s.revision != revision || taken.elapsed() >= share::FRAME_AGE {
                return Ok(s.response());
            }
            let screen = Screen {
                monitor: shot.monitor_index,
                left: shot.origin_x,
                top: shot.origin_y,
                width: shot.physical_width,
                height: shot.physical_height,
            };
            let number = s.on_frame(screen, taken);
            let mut reply = s.response();
            if let Some(tf) = *ctx.state.last_capture_transform.read() {
                if s.phase == Phase::Watching
                    && tf.monitor_index == screen.monitor
                    && (tf.physical_width < screen.width || tf.physical_height < screen.height)
                {
                    reply["region"] = json!({
                        "x":(tf.origin_x-screen.left) as f64 / screen.width as f64,
                        "y":(tf.origin_y-screen.top) as f64 / screen.height as f64,
                        "width":tf.physical_width as f64 / screen.width as f64,
                        "height":tf.physical_height as f64 / screen.height as f64,
                    });
                }
            }
            reply["frame"] = json!(number);
            reply["monitor"] = json!(shot.monitor_index);
            reply["monitors"] = json!(count);
            reply["image"] = Value::String(shot.base64_data);
            Ok(reply)
        }
        "input" => {
            let _guard = host.operation.try_lock().map_err(|_| "上个操作尚未完成")?;
            let mut interrupt = ctx.state.input_epoch.subscribe();
            let (name, args) = {
                let mut slot = host.session.lock();
                let s = require_session(&mut slot, r.id)?;
                if readonly
                    || s.readonly
                    || s.phase != Phase::Manual
                    || s.revision != r.revision
                    || r.sequence <= s.last_sequence
                {
                    return Err("人工控制已失效或输入已过期");
                }
                let screen = s.allowed_frame(r.frame, r.monitor)?;
                let monitors = list_monitors().map_err(|_| "无法核对显示器")?;
                if monitors.get(r.monitor).map(Screen::from) != Some(screen) {
                    return Err("显示器发生变化，请等待刷新");
                }
                let command = r.input.as_ref().ok_or("缺少手势")?.command(screen)?;
                s.last_sequence = r.sequence;
                s.activity = if command.0 == "cua_mouse_action" {
                    "人工操作 · 鼠标"
                } else {
                    "人工操作 · 键盘"
                };
                command
            };
            let result = tokio::select! {
                biased;
                _=interrupt.changed()=>return Err("人工操作已取消"),
                result=dispatcher::dispatch(ctx,caller,name,args)=>result
            };
            if !result.ok {
                return Err("操作未执行，请检查目标是否受保护或已失去焦点");
            }
            Ok(json!({"ok":true,"sequence":r.sequence}))
        }
        "take" | "release" | "pause" | "resume" => {
            {
                let mut slot = host.session.lock();
                let s = require_session(&mut slot, r.id)?;
                if s.revision != r.revision || readonly || s.readonly {
                    return Err("当前状态不允许交接");
                }
                ctx.state.cancel_inputs();
            }
            let _guard = host.operation.lock().await;
            let reply = {
                let mut slot = host.session.lock();
                let s = require_session(&mut slot, r.id)?;
                s.viewer_action(&r.action, r.revision, r.frame, r.monitor)?;
                share::reset_ai(ctx);
                ctx.state.set_session_mode(
                    true,
                    TakeoverMode::Thinking,
                    Some(s.activity.into()),
                    false,
                );
                s.response()
            };
            if r.action == "take" {
                share::notify(ctx);
            }
            Ok(reply)
        }
        _ => Err("未知共享动作"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(input: Value) -> Result<Value, &'static str> {
        let gesture: Gesture = serde_json::from_value(input).map_err(|_| "invalid")?;
        let screen = Screen {
            monitor: 1,
            left: -1920,
            top: -650,
            width: 1920,
            height: 1080,
        };
        gesture.command(screen).map(|(_, v)| v)
    }
    #[test]
    fn normalized_including_last_pixel_and_negative_origin() {
        let a = command(json!({"kind":"drag","x":0,"y":0,"end_x":1,"end_y":1})).unwrap();
        assert_eq!(a["x"], -1920);
        assert_eq!(a["y"], -650);
        assert_eq!(a["end_x"], -1);
        assert_eq!(a["end_y"], 429);
        assert_eq!(a["coord_space"], "screen");
        assert!(command(json!({"kind":"click","x":-0.01,"y":0.1})).is_err());
        assert!(command(json!({"kind":"scroll","x":0,"y":0,"delta":65535})).is_err());
    }
    #[test]
    fn only_complete_bounded_gestures() {
        assert!(command(json!({"kind":"text","text":"文字"})).is_ok());
        assert!(command(json!({"kind":"key","keys":["ctrl","c"]})).is_ok());
        for bad in [
            json!({"kind":"down"}),
            json!({"kind":"key","keys":["ctrl"]}),
            json!({"kind":"text","text":"a".repeat(257)}),
            json!({"kind":"key","keys":["alt","tab"]}),
            json!({"kind":"click","x":0,"y":0,"action":"other"}),
        ] {
            assert!(command(bad).is_err());
        }
    }
}
