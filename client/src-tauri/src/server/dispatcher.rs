use serde::Serialize;
use serde_json::{Value, json};
use tauri::Manager;
use uuid::Uuid;

use lingkong_core::{
    capture::{ScreenshotOptions, capture_annotated_sync, capture_shared_ai_sync},
    dpi::{CoordSpace, monitor_index_for_point, resolve_coordinates},
    input::{
        MouseButtonKind, click_mouse, drag_mouse, move_mouse, scroll_mouse, send_hotkey,
        type_unicode_text,
    },
    state::{PrivacyRule, TakeoverMode},
    window_mgr::{check_point_privacy_blocked, check_shared_input, control_window, list_windows},
};

use super::{CallerContext, ServerCtx};
use crate::win_overlay::move_overlay_to_monitor;

#[derive(Debug, Serialize)]
pub struct ToolDispatchResponse {
    pub ok: bool,
    pub is_error: bool,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_mime: Option<String>,
    pub data: Value,
}

impl ToolDispatchResponse {
    pub fn success(text: impl Into<String>, data: Value) -> Self {
        Self {
            ok: true,
            is_error: false,
            text: text.into(),
            image_base64: None,
            image_mime: None,
            data,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        let m = msg.into();
        Self {
            ok: false,
            is_error: true,
            text: m.clone(),
            image_base64: None,
            image_mime: None,
            data: json!({ "error": m }),
        }
    }
}

fn sync_overlay_monitor(ctx: &ServerCtx, monitor_idx: usize) {
    if let Some(overlay_win) = ctx.app.get_webview_window("overlay") {
        let _ = move_overlay_to_monitor(&overlay_win, &ctx.state, monitor_idx);
    }
}

fn format_caption(caller: &CallerContext, raw: String) -> String {
    if caller.is_remote {
        format!("🌐 [远程: {}] {}", caller.caller_label, raw)
    } else {
        raw
    }
}

pub async fn execute_tool(
    ctx: &ServerCtx,
    caller: &CallerContext,
    name: &str,
    args: Value,
    key: Option<&str>,
) -> ToolDispatchResponse {
    let action = args["action"].as_str().unwrap_or("status");
    if !caller.is_remote && name == "cua_session_control" && action == "stop" {
        super::share::end(ctx, "本机已停止桌面共享");
        ctx.state.cancel_inputs();
    }
    let Ok(operation) = ctx.host.operation.clone().try_lock_owned() else {
        return ToolDispatchResponse::err("当前操作尚未结束，请等待控制权确认");
    };
    let mut interrupt = ctx.state.input_epoch.subscribe();
    {
        let mut slot = ctx.host.session.lock();
        if caller.is_remote {
            let Some(session) = slot.as_mut() else {
                return ToolDispatchResponse::err("共享已结束，请检查目标设备和连接状态");
            };
            if let Err(reason) = session.allow_ai(key, name, &args) {
                return ToolDispatchResponse::err(reason);
            }
            if matches!(
                ctx.state.mode_fast(),
                TakeoverMode::Blocked | TakeoverMode::Yielded
            ) {
                return ToolDispatchResponse::err("本机已中止操作，请重新确认共享");
            }
            if name == "cua_session_control" && matches!(action, "stop" | "pause") {
                if session.background && action == "pause" {
                    return ToolDispatchResponse::success(
                        "后台远控模式下无需调用 pause，会话仍保持就绪；如需结束本次远控请调用 action='stop' 释放后台会话。",
                        json!({"mode":"watching","background":true}),
                    );
                }
                session.needs_screenshot = true;
                session.transition(super::share::Phase::Paused, "AI 已停止操作，等待主控端恢复");
                super::share::reset_ai(ctx);
                ctx.state.set_session_mode(
                    true,
                    TakeoverMode::Thinking,
                    Some(session.activity.into()),
                    false,
                );
                return ToolDispatchResponse::success(session.activity, json!({"mode":"paused"}));
            }
            session.activity = match name {
                "cua_screenshot" => "AI 正在查看桌面",
                "cua_keyboard_action" => "AI 正在使用键盘",
                "cua_mouse_action" | "cua_click_element" => match action {
                    "drag" => "AI 正在拖动",
                    "scroll" => "AI 正在滚动",
                    "move" => "AI 正在移动鼠标",
                    _ => "AI 正在点击",
                },
                "cua_window_manage" => "AI 正在查看窗口",
                _ => "AI 已连接",
            };
        } else if slot.is_some()
            && !(name == "cua_session_control" && matches!(action, "status" | "show_console"))
        {
            return ToolDispatchResponse::err("桌面共享中，请先在本机停止共享");
        }
    }
    // Blocking screen captures cannot be interrupted safely. Keep their lock
    // until all writes to the AI coordinate transform have completed.
    let result = if name == "cua_screenshot" {
        let (cx, who) = (ctx.clone(), caller.clone());
        match tokio::spawn(async move {
            let _operation = operation;
            dispatch(&cx, &who, "cua_screenshot", args).await
        })
        .await
        {
            Ok(value) => value,
            Err(_) => return ToolDispatchResponse::err("截图任务中止"),
        }
    } else {
        let _operation = operation;
        tokio::select! {
            biased;
            _=interrupt.changed()=>return ToolDispatchResponse::err("控制权已变更，操作已取消"),
            result=dispatch(ctx,caller,name,args)=>result,
        }
    };
    if caller.is_remote {
        let mut slot = ctx.host.session.lock();
        let Some(session) = slot.as_mut().filter(|s| {
            Some(s.ai_key) == key.and_then(|k| Uuid::parse_str(k).ok())
                && !s.expired(std::time::Instant::now())
        }) else {
            return ToolDispatchResponse::err("共享已变更，旧请求已失效");
        };
        if result.ok && name == "cua_screenshot" {
            session.needs_screenshot = false;
        }
    }
    result
}

pub(super) async fn dispatch(
    ctx: &ServerCtx,
    caller: &CallerContext,
    name: &str,
    args: Value,
) -> ToolDispatchResponse {
    lingkong_core::input::with_shared_input(caller.is_remote, run_tool(ctx, caller, name, args))
        .await
}

async fn run_tool(
    ctx: &ServerCtx,
    caller: &CallerContext,
    name: &str,
    args: Value,
) -> ToolDispatchResponse {
    let state = &ctx.state;

    // Enforce Remote Read-Only Guardrail when enabled on the controlled device
    if caller.is_remote && state.config.read().remote_read_only {
        let is_read_only_allowed = match name {
            "cua_screenshot" | "cua_flight_log" => true,
            "cua_window_manage" => args.get("action").and_then(Value::as_str) == Some("list"),
            "cua_privacy_shield" => args.get("action").and_then(Value::as_str) == Some("list"),
            "cua_session_control" => matches!(
                args.get("action").and_then(Value::as_str),
                Some("status" | "thinking" | "stop")
            ),
            _ => false,
        };
        if !is_read_only_allowed {
            return ToolDispatchResponse::err(format!(
                "安全护栏拦截：被控端已开启「仅允许远程观屏（只读模式）」，禁止来自 [{}] 的 `{}` 操控指令。",
                caller.caller_label, name
            ));
        }
    }

    match name {
        "cua_session_control" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("status");
            let status_txt = args
                .get("status_text")
                .and_then(Value::as_str)
                .map(|s| format_caption(caller, s.to_string()));

            let snap = match action {
                "start" | "controlling" => state.set_session_mode(
                    true,
                    TakeoverMode::Controlling,
                    Some(status_txt.unwrap_or_else(|| {
                        format_caption(caller, "🟠 灵控已接管桌面 · 正在执行操作".into())
                    })),
                    action == "start",
                ),
                "thinking" => state.set_session_mode(
                    true,
                    TakeoverMode::Thinking,
                    Some(status_txt.unwrap_or_else(|| {
                        format_caption(caller, "🔍 灵控正在观察屏幕并推理下一步…".into())
                    })),
                    false,
                ),
                "pause" => state.set_session_mode(
                    true,
                    TakeoverMode::Yielded,
                    Some(status_txt.unwrap_or_else(|| "⏸ 会话已暂停 · 等待恢复".into())),
                    false,
                ),
                "resume" => state.set_session_mode(
                    true,
                    TakeoverMode::Controlling,
                    Some(status_txt.unwrap_or_else(|| "🟠 灵控已恢复桌面接管".into())),
                    false,
                ),
                "stop" => state.set_session_mode(
                    false,
                    TakeoverMode::Idle,
                    Some(status_txt.unwrap_or_else(|| "待命 · 灵控已释放桌面控制权".into())),
                    false,
                ),
                "show_console" => {
                    if let Some(w) = ctx.app.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.unminimize();
                        let _ = w.set_focus();
                    }
                    state.snapshot()
                }
                "status" => state.snapshot(),
                other => return ToolDispatchResponse::err(format!("未知会话动作: {}", other)),
            };

            if !caller.is_remote
                && state.config.read().flight_recorder_enabled
                && !matches!(action, "status" | "show_console")
            {
                let _ = state.recorder.append_event(
                    &snap.session_id,
                    "session_control",
                    json!({ "action": action, "mode": snap.mode, "status_text": snap.status_text }),
                    None,
                );
            }

            ToolDispatchResponse::success(
                format!(
                    "会话状态已切换为 {:?} (active={})：{}",
                    snap.mode, snap.active, snap.status_text
                ),
                if caller.is_remote {
                    json!({"active":snap.active,"mode":snap.mode})
                } else {
                    serde_json::to_value(&snap).unwrap_or_default()
                },
            )
        }

        "cua_screenshot" => {
            let mut opts: ScreenshotOptions =
                serde_json::from_value(args.clone()).unwrap_or_default();
            // Adaptive bandwidth optimization: for remote/relay callers without explicit overrides,
            // default to 1280px JPEG @ quality 70 (typically 45-90 KB instead of 500+ KB lossless).
            if opts.max_width.is_none() && opts.region.is_none() {
                opts.max_width = Some(1280);
            }
            if opts.quality.is_none() {
                opts.quality = Some(if caller.is_remote { 70 } else { 75 });
            }
            sync_overlay_monitor(ctx, opts.monitor);

            let st_clone = state.clone();
            let opts_clone = opts.clone();
            let shared = caller.is_remote;
            match tokio::task::spawn_blocking(move || {
                if shared {
                    capture_shared_ai_sync(&st_clone, &opts_clone)
                } else {
                    capture_annotated_sync(&st_clone, &opts_clone)
                }
            })
            .await
            {
                Ok(Ok(res)) => {
                    let encoded_kb = ((res.encoded_bytes as f64) / 1024.0 * 10.0).round() / 10.0;
                    let meta = json!({
                        "monitor_index": res.monitor_index,
                        "physical_size": [res.physical_width, res.physical_height],
                        "image_size": [res.image_width, res.image_height],
                        "encoded_bytes": res.encoded_bytes,
                        "encoded_kb": encoded_kb,
                        "mime_type": res.mime_type,
                        "origin": [res.origin_x, res.origin_y],
                        "cursor_screen": [res.cursor_x, res.cursor_y],
                        "overlay": opts.overlay,
                        "is_region_crop": opts.region.is_some(),
                        "redacted_windows": if shared {json!(res.redacted_windows.len())}else{json!(res.redacted_windows)},
                        "som_elements": res.som_elements,
                        "saved_frame_path": if shared {None} else {res.saved_frame_path},
                    });
                    let summary = format!(
                        "已完成显示器 #{} {}截图（{} {}x{}，体积 {:.1} KB，区域原点 ({}, {})，AI 光标位于 ({}, {})，SoM 元素 {} 个，隐私打码 {} 个）。",
                        res.monitor_index,
                        if opts.region.is_some() {
                            "局部特写"
                        } else {
                            ""
                        },
                        res.mime_type,
                        res.image_width,
                        res.image_height,
                        encoded_kb,
                        res.origin_x,
                        res.origin_y,
                        res.cursor_x,
                        res.cursor_y,
                        res.som_elements.len(),
                        res.redacted_windows.len()
                    );
                    ToolDispatchResponse {
                        ok: true,
                        is_error: false,
                        text: summary,
                        image_base64: Some(res.base64_data),
                        image_mime: Some(res.mime_type),
                        data: meta,
                    }
                }
                Ok(Err(e)) => ToolDispatchResponse::err(format!("截图失败: {}", e)),
                Err(e) => ToolDispatchResponse::err(format!("截图任务异常: {}", e)),
            }
        }

        "cua_mouse_action" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("move");
            let space: CoordSpace = args
                .get("coord_space")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or(CoordSpace::Image);
            let mon_idx = args.get("monitor").and_then(Value::as_u64).unwrap_or(0) as usize;
            let smooth = args.get("smooth").and_then(Value::as_bool).unwrap_or(true);
            let custom_caption = args.get("caption").and_then(Value::as_str);

            let session_id = match state.ensure_controllable("🟠 灵控正在操控鼠标…") {
                Ok(id) => id,
                Err(e) => return ToolDispatchResponse::err(e.to_string()),
            };

            let last_tf = *state.last_capture_transform.read();
            let resolved_xy = match (
                args.get("x").and_then(Value::as_f64),
                args.get("y").and_then(Value::as_f64),
            ) {
                (Some(rx), Some(ry)) => {
                    match resolve_coordinates(rx, ry, space, mon_idx, last_tf) {
                        Ok(pt) => Some(pt),
                        Err(e) => return ToolDispatchResponse::err(e.to_string()),
                    }
                }
                _ => None,
            };

            if caller.is_remote && resolved_xy.is_none() {
                return ToolDispatchResponse::err("共享操作需要明确的目标坐标");
            }
            if caller.is_remote {
                if let Err(e) = check_shared_input(&state.privacy_rules.read(), resolved_xy) {
                    return ToolDispatchResponse::err(e.to_string());
                }
            }
            if let Some((px, py)) = resolved_xy {
                let target_mon = monitor_index_for_point(px, py);
                sync_overlay_monitor(ctx, target_mon);

                let cfg = state.config.read().clone();
                let rules = state.privacy_rules.read().clone();
                if let Some(blocked) =
                    check_point_privacy_blocked(px, py, &rules, cfg.privacy_shield_enabled)
                {
                    if caller.is_remote {
                        return ToolDispatchResponse::err("目标受保护");
                    }
                    return ToolDispatchResponse::err(format!(
                        "安全护栏拦截：目标坐标 ({}, {}) 位于受隐私护盾保护的窗口「{}」(匹配规则: {}) 内，禁止操作！",
                        px, py, blocked.title, blocked.matched_rule
                    ));
                }
            }

            let res_pt = match action {
                "move" => {
                    let Some((px, py)) = resolved_xy else {
                        return ToolDispatchResponse::err("move 操作必须提供 x 和 y 坐标");
                    };
                    state.record_action_caption(
                        custom_caption
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("🤖 移动鼠标至 ({}, {})", px, py)),
                    );
                    if let Err(e) = move_mouse(state, px, py, smooth).await {
                        return ToolDispatchResponse::err(e.to_string());
                    }
                    (px, py)
                }
                "click" | "double_click" | "right_click" | "middle_click" => {
                    let (btn, dbl, verb) = match action {
                        "double_click" => (MouseButtonKind::Left, true, "双击"),
                        "right_click" => (MouseButtonKind::Right, false, "右键点击"),
                        "middle_click" => (MouseButtonKind::Middle, false, "中键点击"),
                        _ => (MouseButtonKind::Left, false, "左键点击"),
                    };
                    let cap = custom_caption.map(|s| s.to_string()).unwrap_or_else(|| {
                        if let Some((px, py)) = resolved_xy {
                            format!("🤖 {} ({}, {})", verb, px, py)
                        } else {
                            format!("🤖 原地{}", verb)
                        }
                    });
                    state.record_action_caption(cap);
                    match click_mouse(
                        state,
                        resolved_xy.map(|p| p.0),
                        resolved_xy.map(|p| p.1),
                        btn,
                        dbl,
                        smooth,
                    )
                    .await
                    {
                        Ok(pt) => pt,
                        Err(e) => return ToolDispatchResponse::err(e.to_string()),
                    }
                }
                "drag" => {
                    let Some((sx, sy)) = resolved_xy else {
                        return ToolDispatchResponse::err("drag 操作必须提供起点 x, y");
                    };
                    let (Some(ex_raw), Some(ey_raw)) = (
                        args.get("end_x").and_then(Value::as_f64),
                        args.get("end_y").and_then(Value::as_f64),
                    ) else {
                        return ToolDispatchResponse::err("drag 操作必须提供终点 end_x, end_y");
                    };
                    let (ex, ey) =
                        match resolve_coordinates(ex_raw, ey_raw, space, mon_idx, last_tf) {
                            Ok(pt) => pt,
                            Err(e) => return ToolDispatchResponse::err(e.to_string()),
                        };
                    state.record_action_caption(
                        custom_caption.map(|s| s.to_string()).unwrap_or_else(|| {
                            format!("🤖 拖拽 ({}, {}) → ({}, {})", sx, sy, ex, ey)
                        }),
                    );
                    if caller.is_remote {
                        if let Err(e) =
                            check_shared_input(&state.privacy_rules.read(), Some((ex, ey)))
                        {
                            return ToolDispatchResponse::err(e.to_string());
                        }
                    }
                    if let Err(e) = drag_mouse(state, sx, sy, ex, ey).await {
                        return ToolDispatchResponse::err(e.to_string());
                    }
                    (ex, ey)
                }
                "scroll" => {
                    let delta = args
                        .get("scroll_delta")
                        .and_then(Value::as_i64)
                        .unwrap_or(-3) as i32;
                    state.record_action_caption(
                        custom_caption
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("🤖 滚轮滚动 ({:+})", delta)),
                    );
                    match scroll_mouse(
                        state,
                        resolved_xy.map(|p| p.0),
                        resolved_xy.map(|p| p.1),
                        delta,
                    )
                    .await
                    {
                        Ok(pt) => pt,
                        Err(e) => return ToolDispatchResponse::err(e.to_string()),
                    }
                }
                other => return ToolDispatchResponse::err(format!("不支持的鼠标动作: {}", other)),
            };

            if !caller.is_remote && state.config.read().flight_recorder_enabled {
                let _ = state.recorder.append_event(
                    &session_id,
                    "mouse_action",
                    json!({ "action": action, "cursor": [res_pt.0, res_pt.1] }),
                    None,
                );
            }

            ToolDispatchResponse::success(
                format!(
                    "鼠标动作 `{}` 执行成功，当前物理坐标 ({}, {})",
                    action, res_pt.0, res_pt.1
                ),
                json!({ "action": action, "cursor_x": res_pt.0, "cursor_y": res_pt.1 }),
            )
        }

        "cua_click_element" => {
            let Some(tag_id) = args.get("tag_id").and_then(Value::as_u64) else {
                return ToolDispatchResponse::err("必须提供 tag_id");
            };
            let button_str = args.get("button").and_then(Value::as_str).unwrap_or("left");

            let elem = state
                .last_som_elements
                .read()
                .iter()
                .find(|e| e.tag_id == tag_id as u32)
                .cloned();
            let Some(el) = elem else {
                return ToolDispatchResponse::err(format!(
                    "未找到编号为 [{}] 的 SoM 元素，请先调用 cua_screenshot(overlay='som') 获取最新界面元素列表。",
                    tag_id
                ));
            };

            let session_id = match state.ensure_controllable("🟠 灵控正在点击智能识别元素…")
            {
                Ok(id) => id,
                Err(e) => return ToolDispatchResponse::err(e.to_string()),
            };

            if caller.is_remote {
                if let Err(e) = check_shared_input(
                    &state.privacy_rules.read(),
                    Some((el.center_x, el.center_y)),
                ) {
                    return ToolDispatchResponse::err(e.to_string());
                }
            }
            let target_mon = monitor_index_for_point(el.center_x, el.center_y);
            sync_overlay_monitor(ctx, target_mon);

            let (btn, dbl) = match button_str {
                "right" => (MouseButtonKind::Right, false),
                "double" => (MouseButtonKind::Left, true),
                _ => (MouseButtonKind::Left, false),
            };

            state.record_action_caption(format!(
                "🎯 点击元素 [{}] {} 「{}」 ({}, {})",
                el.tag_id, el.role, el.name, el.center_x, el.center_y
            ));

            if let Err(e) =
                click_mouse(state, Some(el.center_x), Some(el.center_y), btn, dbl, true).await
            {
                return ToolDispatchResponse::err(e.to_string());
            }

            if !caller.is_remote && state.config.read().flight_recorder_enabled {
                let _ = state.recorder.append_event(
                    &session_id,
                    "click_som_element",
                    serde_json::to_value(&el).unwrap_or_default(),
                    None,
                );
            }

            ToolDispatchResponse::success(
                format!(
                    "已精准点击元素 [{}] {} 「{}」，坐标 ({}, {})",
                    el.tag_id, el.role, el.name, el.center_x, el.center_y
                ),
                serde_json::to_value(&el).unwrap_or_default(),
            )
        }

        "cua_keyboard_action" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("type");
            if caller.is_remote {
                if let Err(e) = check_shared_input(&state.privacy_rules.read(), None) {
                    return ToolDispatchResponse::err(e.to_string());
                }
            }
            let session_id = match state.ensure_controllable("🟠 灵控正在执行键盘输入…")
            {
                Ok(id) => id,
                Err(e) => return ToolDispatchResponse::err(e.to_string()),
            };

            match action {
                "type" => {
                    let Some(text) = args.get("text").and_then(Value::as_str) else {
                        return ToolDispatchResponse::err("type 动作必须提供 text 字符串");
                    };
                    state.record_action_caption(format!(
                        "⌨ 正在输入文本（共 {} 个字符）",
                        text.chars().count()
                    ));
                    if let Err(e) = type_unicode_text(state, text).await {
                        return ToolDispatchResponse::err(e.to_string());
                    }
                    if !caller.is_remote && state.config.read().flight_recorder_enabled {
                        let _ = state.recorder.append_event(
                            &session_id,
                            "keyboard_type",
                            json!({ "char_len": text.chars().count() }),
                            None,
                        );
                    }
                    ToolDispatchResponse::success(
                        format!("已成功输入 {} 个字符", text.chars().count()),
                        json!({ "typed_chars": text.chars().count() }),
                    )
                }
                "hotkey" | "press" => {
                    let keys: Vec<String> = args
                        .get("keys")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(|s| s.to_string())
                                .collect()
                        })
                        .unwrap_or_default();
                    if keys.is_empty() {
                        return ToolDispatchResponse::err("hotkey/press 必须提供非空 keys 数组");
                    }
                    match send_hotkey(state, &keys).await {
                        Ok(combo) => {
                            state.record_action_caption(format!(
                                "⌨ 发送快捷键（{} 个键）",
                                keys.len()
                            ));
                            if !caller.is_remote && state.config.read().flight_recorder_enabled {
                                let _ = state.recorder.append_event(
                                    &session_id,
                                    "keyboard_hotkey",
                                    json!({ "key_count": keys.len() }),
                                    None,
                                );
                            }
                            ToolDispatchResponse::success(
                                format!("已发送按键组合: {}", combo),
                                json!({ "combo": combo }),
                            )
                        }
                        Err(e) => ToolDispatchResponse::err(e.to_string()),
                    }
                }
                other => ToolDispatchResponse::err(format!("未知键盘动作: {}", other)),
            }
        }

        "cua_window_manage" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
            let rules = state.privacy_rules.read().clone();
            if action == "list" {
                let mut wins = list_windows(&rules);
                if caller.is_remote {
                    wins.retain(|w| {
                        w.pid != std::process::id()
                            && !w.is_privacy_protected
                            && !w.process_name.is_empty()
                    });
                }
                return ToolDispatchResponse::success(
                    format!("当前共有 {} 个可见桌面窗口", wins.len()),
                    json!({ "windows": wins }),
                );
            }
            if caller.is_remote {
                return ToolDispatchResponse::err(
                    "共享模式仅允许列出未受保护的窗口，请使用画面交互",
                );
            }
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            if query.is_empty() {
                return ToolDispatchResponse::err("必须提供窗口标题关键词、进程名或 PID (query)");
            }
            match control_window(action, query, &rules) {
                Ok(win) => {
                    state.record_action_caption(format!("🪟 窗口 {}：「{}」", action, win.title));
                    ToolDispatchResponse::success(
                        format!("已对窗口「{}」执行 `{}`", win.title, action),
                        serde_json::to_value(&win).unwrap_or_default(),
                    )
                }
                Err(e) => ToolDispatchResponse::err(e.to_string()),
            }
        }

        "cua_privacy_shield" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
            match action {
                "list" => {
                    let rules = state.privacy_rules.read().clone();
                    let enabled = state.config.read().privacy_shield_enabled;
                    ToolDispatchResponse::success(
                        format!(
                            "隐私护盾状态: {}，规则数: {}",
                            if enabled { "已开启" } else { "已关闭" },
                            rules.len()
                        ),
                        json!({ "enabled": enabled, "rules": rules }),
                    )
                }
                "add" => {
                    let pat = args
                        .get("pattern")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if pat.is_empty() {
                        return ToolDispatchResponse::err("pattern 不能为空");
                    }
                    let cloned = {
                        let mut rules = state.privacy_rules.write();
                        if !rules.iter().any(|r| r.pattern.eq_ignore_ascii_case(pat)) {
                            rules.push(PrivacyRule {
                                id: format!("rule-{}", Uuid::new_v4().simple()),
                                pattern: pat.to_string(),
                                enabled: true,
                            });
                        }
                        rules.clone()
                    };
                    state.persist_settings();
                    ToolDispatchResponse::success(
                        format!("已添加并保存隐私打码规则: 「{}」", pat),
                        json!({ "rules": cloned }),
                    )
                }
                "remove" => {
                    let pat = args
                        .get("pattern")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    let cloned = {
                        let mut rules = state.privacy_rules.write();
                        rules.retain(|r| !r.pattern.eq_ignore_ascii_case(pat) && r.id != pat);
                        rules.clone()
                    };
                    state.persist_settings();
                    ToolDispatchResponse::success(
                        format!("已移除并保存隐私规则: 「{}」", pat),
                        json!({ "rules": cloned }),
                    )
                }
                "set_enabled" => {
                    let en = args.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                    state.config.write().privacy_shield_enabled = en;
                    state.persist_settings();
                    ToolDispatchResponse::success(
                        format!("隐私护盾已{}", if en { "启用" } else { "停用" }),
                        json!({ "enabled": en }),
                    )
                }
                other => ToolDispatchResponse::err(format!("未知动作: {}", other)),
            }
        }

        "cua_flight_log" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("list_sessions");
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(30) as usize;
            match action {
                "list_sessions" => {
                    let sessions = state.recorder.list_sessions(limit);
                    ToolDispatchResponse::success(
                        format!("共找到 {} 条本机会话记录", sessions.len()),
                        json!({ "sessions": sessions }),
                    )
                }
                "get_events" => {
                    let sid = args
                        .get("session_id")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| state.snapshot().session_id);
                    let events = state.recorder.read_session_events(&sid, limit);
                    ToolDispatchResponse::success(
                        format!("读取会话 {} 共 {} 条审计事件", sid, events.len()),
                        json!({ "session_id": sid, "events": events }),
                    )
                }
                other => ToolDispatchResponse::err(format!("未知动作: {}", other)),
            }
        }

        other => ToolDispatchResponse::err(format!("未知工具名: {}", other)),
    }
}
