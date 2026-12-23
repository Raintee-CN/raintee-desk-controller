use anyhow::{Context, Result};
use lingkong_mcp::ssh::{self, DESKTOP_BASE as LOCAL_DAEMON_BASE, Mode};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn update_lock() -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    Ok(executable.with_file_name(".lingkong-update.lock"))
}

fn check_installation() -> Result<()> {
    anyhow::ensure!(
        !update_lock()?.try_exists().unwrap_or(true),
        "灵控正在更新，请等待安装完成。"
    );
    Ok(())
}

fn read_relay_url() -> Option<String> {
    fs::read_to_string(app_data_dir().join("config.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| {
            v.pointer("/config/relay_url")
                .and_then(Value::as_str)
                .map(|s| s.trim().trim_end_matches('/').to_string())
        })
        .filter(|s| !s.is_empty())
}

fn normalize_device_code(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let digits = clean.strip_prefix("LK").unwrap_or(&clean);
    if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_digit()) {
        format!("LK-{}-{}", &digits[..3], &digits[3..])
    } else {
        raw.trim().to_uppercase()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RemoteDevice {
    id: String,
    name: String,
    url: String,
    token: String,
    #[serde(default)]
    note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeviceRoster {
    #[serde(default = "default_local")]
    active_device_id: String,
    #[serde(default)]
    devices: Vec<RemoteDevice>,
}

fn default_local() -> String {
    "local".to_string()
}

impl Default for DeviceRoster {
    fn default() -> Self {
        Self {
            active_device_id: default_local(),
            devices: Vec::new(),
        }
    }
}

fn app_data_dir() -> PathBuf {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("LingKong");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn read_local_auth_token() -> Option<String> {
    fs::read_to_string(app_data_dir().join("auth.token"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn load_roster() -> Result<DeviceRoster> {
    match fs::read_to_string(app_data_dir().join("devices.json")) {
        Ok(raw) => serde_json::from_str(&raw).context("设备列表无效，已停止调用。"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(DeviceRoster::default()),
        Err(e) => Err(e).context("无法读取设备列表，已停止调用。"),
    }
}

fn save_roster(roster: &DeviceRoster) -> Result<()> {
    let raw = serde_json::to_string_pretty(roster)?;
    fs::write(app_data_dir().join("devices.json"), raw)?;
    Ok(())
}

fn local_caller_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "LingKong-MCP".to_string())
}

fn locate_gui_daemon_exe() -> Option<PathBuf> {
    let cur = std::env::current_exe().ok()?;
    let dir = cur.parent()?;
    let sibling = dir.join("lingkong.exe");
    if sibling.exists() {
        return Some(sibling);
    }
    None
}

async fn ensure_local_daemon_running(client: &Client) -> Result<String> {
    if client
        .get(format!("{}/api/ping", LOCAL_DAEMON_BASE))
        .timeout(Duration::from_millis(400))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
    {
        if let Some(tok) = read_local_auth_token() {
            return Ok(tok);
        }
    }

    check_installation()?;
    if let Some(gui_exe) = locate_gui_daemon_exe() {
        let _ = Command::new(gui_exe)
            .arg("--background")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();

        for _ in 0..35 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if client
                .get(format!("{}/api/ping", LOCAL_DAEMON_BASE))
                .timeout(Duration::from_millis(400))
                .send()
                .await
                .map(|r| r.status().is_success())
                .unwrap_or(false)
            {
                if let Some(tok) = read_local_auth_token() {
                    return Ok(tok);
                }
            }
        }
    }

    anyhow::bail!(
        "无法连接本机 LingKong 灵控守护进程 ({})，请确认 lingkong.exe 已启动。",
        LOCAL_DAEMON_BASE
    )
}

fn device_manage_tool_schema() -> Value {
    json!({
        "name": "cua_device_manage",
        "description": "远程桌面可使用 connect 配对后直接调用工具。已信任的主控会按需后台连接，无需打开观屏窗口。遇到用户暂停或接管时停止操作。使用 route 查询当前实时共享的线路和局域网可达性。由 AI 判断是否选择 lan 直连或 relay 中继，尊重用户已选线路。多设备互联管理：支持通过「识别码 + 6位数字临时验证码」一键连接远程电脑（action='connect'），也支持列出设备、切换目标、测速或移除设备。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "connect", "use", "add", "remove", "ping", "route"],
                    "description": "connect 通过识别码+6位验证码连接并切换目标，list 列出设备，use 切换目标，add 添加设备，remove 移除，ping 测速"
                },
                "route": { "type":"string","enum":["status","lan","relay","auto"],"description":"action=route 时，status 查询，lan 选择可用直连，relay 使用中继，auto 在已验证直连可用时优先直连" },
                "device_code": { "type": "string", "description": "对方设备识别码（支持六位数字）" },
                "pin": { "type": "string", "description": "对方屏幕显示的 6 位数字临时验证码" },
                "device_id": { "type": "string", "description": "目标设备 ID 或别名（'local' 表示切回本机）" },
                "pair_string": { "type": "string", "description": "可选：对方配对串 lingkong://..." },
                "name": { "type": "string", "description": "可选：设备别名（如 '公司台式机'）" },
                "url": { "type": "string", "description": "可选：手动指定设备地址" },
                "token": { "type": "string", "description": "可选：手动指定长期密钥" }
            },
            "required": ["action"]
        }
    })
}

fn parse_pair_string(pair: &str) -> Result<(String, String, String)> {
    let body = pair
        .trim()
        .strip_prefix("lingkong://")
        .unwrap_or(pair.trim());
    let parts: Vec<&str> = body.split('|').collect();
    if parts.len() < 2 {
        anyhow::bail!("配对串格式无效，应为 lingkong://http://<IP>:19828|<token>|<name>");
    }
    let url = parts[0].trim().trim_end_matches('/').to_string();
    let token = parts[1].trim().to_string();
    let name = parts
        .get(2)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| url.clone());
    Ok((url, token, name))
}

async fn handle_device_manage(client: &Client, args: &Value) -> Value {
    let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
    let Ok(mut roster) = load_roster() else {
        return json!({"isError":true, "content":[{"type":"text","text":"设备列表不可用，请在灵控中检查。"}]});
    };
    let previous = roster.active_device_id.clone();

    if action == "route" {
        let result: Result<Value> = async {
            let target = resolve_device(&roster, args["device_id"].as_str())?
                .context("请指定已配对的远程设备")?;
            let token = read_local_auth_token().context(VIEW_REQUIRED)?;
            let response = client
                .post(format!("{LOCAL_DAEMON_BASE}/api/view-route"))
                .bearer_auth(token)
                .json(
                    &json!({"device":target.id,"route":args["route"].as_str().unwrap_or("status")}),
                )
                .send()
                .await?
                .error_for_status()?
                .json::<Value>()
                .await?;
            Ok(response)
        }
        .await;
        let data = result.unwrap_or_else(
            |_| json!({"ok":false,"error":"无法获取线路，请确认目标设备与观屏状态"}),
        );
        return json!({"isError":data["ok"]!=true,"content":[{"type":"text","text":data.to_string()}]});
    }
    let (is_err, text, data) = match action {
        "list" => {
            let safe_devices: Vec<Value> = roster
                .devices
                .iter()
                .map(|d| {
                    json!({
                        "id": d.id,
                        "name": d.name,
                        "url": d.url,
                        "note": d.note,
                        "is_active": d.id == roster.active_device_id
                    })
                })
                .collect();
            (
                false,
                format!(
                    "当前激活控制目标: `{}`，已配置远程设备 {} 台。",
                    roster.active_device_id,
                    roster.devices.len()
                ),
                json!({
                    "active_device_id": roster.active_device_id,
                    "local": { "id": "local", "name": format!("本机 ({})", local_caller_name()), "url": LOCAL_DAEMON_BASE },
                    "remote_devices": safe_devices
                }),
            )
        }
        "use" => {
            let target = args
                .get("device_id")
                .and_then(Value::as_str)
                .unwrap_or("local")
                .trim();
            if target.eq_ignore_ascii_case("local") || target == "本机" {
                roster.active_device_id = "local".into();
                (
                    false,
                    "已切换默认控制目标为：本机 (local)".into(),
                    json!({ "active_device_id": "local" }),
                )
            } else if let Ok(Some(dev)) = resolve_device(&roster, Some(target)).map(|d| d.cloned())
            {
                roster.active_device_id = dev.id.clone();
                (
                    false,
                    format!(
                        "已切换默认控制目标为远程设备：「{}」({})",
                        dev.name, dev.url
                    ),
                    json!({ "active_device_id": dev.id, "name": dev.name, "url": dev.url }),
                )
            } else {
                (
                    true,
                    format!(
                        "未找到设备「{}」，请先调用 cua_device_manage(action='list') 查看可用设备。",
                        target
                    ),
                    json!({ "error": "device_not_found" }),
                )
            }
        }
        "add" | "connect" => {
            let parsed = if let Some(ps) = args.get("pair_string").and_then(Value::as_str) {
                parse_pair_string(ps).map(|(u, t, n)| (u, t, n, None))
            } else if let Some(raw_code) = args
                .get("device_code")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                let code = normalize_device_code(raw_code);
                let pin = args
                    .get("pin")
                    .or_else(|| args.get("token"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if pin.is_empty() {
                    Err(anyhow::anyhow!("请提供对方的 6 位数字临时验证码 (pin)"))
                } else if let Some(relay) = read_relay_url() {
                    let url = format!("{}/relay/{}", relay, code);
                    let name = args
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.trim().to_string())
                        .unwrap_or_else(|| code.clone());
                    Ok((url, pin, name, Some(code)))
                } else {
                    Err(anyhow::anyhow!(
                        "请先在「系统设置 → 中继与连接」中设置中继地址"
                    ))
                }
            } else {
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .trim_end_matches('/')
                    .to_string();
                let token = args
                    .get("token")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&url)
                    .trim()
                    .to_string();
                if url.is_empty() || token.is_empty() {
                    Err(anyhow::anyhow!(
                        "请提供 device_code + pin，或 pair_string，或 url + token"
                    ))
                } else {
                    Ok((url, token, name, None))
                }
            };
            match parsed {
                Ok((url, token, name, default_id)) => {
                    let id = args
                        .get("device_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.trim().to_string())
                        .or(default_id)
                        .unwrap_or_else(|| {
                            let ts = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() % 1_000_000)
                                .unwrap_or(1);
                            format!("dev-{}", ts)
                        });
                    if !valid_device_id(&id, &token) {
                        return json!({"isError":true,"content":[{"type":"text","text":"无效的远程设备 ID，请重新配对。"}]});
                    }
                    roster.devices.retain(|d| d.id != id && d.url != url);
                    roster.devices.push(RemoteDevice {
                        id: id.clone(),
                        name: name.clone(),
                        url: url.clone(),
                        token,
                        note: String::new(),
                    });
                    if action == "connect" {
                        roster.active_device_id = id.clone();
                    }
                    (
                        false,
                        format!(
                            "已{}远程设备「{}」(识别码/ID={}, url={})",
                            if action == "connect" {
                                "连接并切换至"
                            } else {
                                "添加"
                            },
                            name,
                            id,
                            url
                        ),
                        json!({ "id": id, "name": name, "url": url, "active_device_id": roster.active_device_id }),
                    )
                }
                Err(e) => (true, e.to_string(), json!({ "error": e.to_string() })),
            }
        }
        "remove" => {
            let target = args.get("device_id").and_then(Value::as_str).unwrap_or("");
            roster
                .devices
                .retain(|d| d.id != target && !d.name.eq_ignore_ascii_case(target));
            if roster.active_device_id == target {
                roster.active_device_id = "local".into();
            }
            (
                false,
                format!("已移除远程设备「{}」", target),
                json!({ "active_device_id": roster.active_device_id }),
            )
        }
        "ping" => {
            let target = args
                .get("device_id")
                .and_then(Value::as_str)
                .unwrap_or(&roster.active_device_id);
            if target == "local" {
                let t0 = Instant::now();
                let ok = ensure_local_daemon_running(client).await.is_ok();
                (
                    !ok,
                    format!(
                        "本机守护进程{} ({} ms)",
                        if ok { "在线" } else { "离线" },
                        t0.elapsed().as_millis()
                    ),
                    json!({ "device": "local", "online": ok, "latency_ms": t0.elapsed().as_millis() }),
                )
            } else if let Some(dev) = roster
                .devices
                .iter()
                .find(|d| d.id == target || d.name.eq_ignore_ascii_case(target))
            {
                let t0 = Instant::now();
                match client
                    .get(format!("{}/api/health", dev.url))
                    .bearer_auth(&dev.token)
                    .header("X-LingKong-Caller", local_caller_name())
                    .timeout(Duration::from_secs(4))
                    .send()
                    .await
                {
                    Ok(resp) => {
                        let code = resp.status().as_u16();
                        let ms = t0.elapsed().as_millis();
                        (
                            code != 200,
                            format!("远程设备「{}」响应 HTTP {} ({} ms)", dev.name, code, ms),
                            json!({ "device": dev.name, "status_code": code, "latency_ms": ms }),
                        )
                    }
                    Err(e) => (
                        true,
                        format!("远程设备「{}」连接失败: {}", dev.name, e),
                        json!({ "device": dev.name, "error": e.to_string() }),
                    ),
                }
            } else {
                (
                    true,
                    format!("未找到目标设备: {}", target),
                    json!({ "error": "device_not_found" }),
                )
            }
        }
        other => (
            true,
            format!("未知操作: {}", other),
            json!({ "error": other }),
        ),
    };

    if !is_err
        && matches!(action, "use" | "connect" | "add" | "remove")
        && save_roster(&roster).is_err()
    {
        return json!({"isError":true,"content":[{"type":"text","text":"无法保存设备列表，请检查设备设置。"}]});
    }
    if !is_err
        && roster.active_device_id == "local"
        && previous != roster.active_device_id
        && resolve_device(&roster, None).is_ok()
        && let Some(token) = read_local_auth_token()
        && let Some(event) = focus_notice(&roster.active_device_id, "cua_device_manage", None)
    {
        report_focus(client, &token, event).await;
    }
    json!({
        "content": [{
            "type": "text",
            "text": format!("{}\n{}", text, serde_json::to_string_pretty(&data).unwrap_or_default())
        }],
        "isError": is_err
    })
}

fn valid_device_id(id: &str, token: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.eq_ignore_ascii_case("local")
        && id != "本机"
        && id != token
}

fn resolve_device<'a>(
    roster: &'a DeviceRoster,
    explicit: Option<&str>,
) -> Result<Option<&'a RemoteDevice>> {
    let target = explicit.unwrap_or(&roster.active_device_id).trim();
    if target.eq_ignore_ascii_case("local") || target == "本机" {
        return Ok(None);
    }
    anyhow::ensure!(!target.is_empty(), "目标设备不能为空");
    let remote = if let Some(d) = roster.devices.iter().find(|d| d.id == target) {
        d
    } else {
        // A removed default ID must not silently resolve to some other machine's name.
        anyhow::ensure!(explicit.is_some(), "当前设备已不可用，请重新选择设备。");
        let mut by_alias = roster
            .devices
            .iter()
            .filter(|d| d.name.eq_ignore_ascii_case(target));
        let d = by_alias
            .next()
            .context("未找到目标设备，请先检查灵控「桌面远控」中的设备列表。")?;
        anyhow::ensure!(by_alias.next().is_none(), "别名重复，请指定设备 ID。");
        d
    };
    anyhow::ensure!(
        valid_device_id(&remote.id, &remote.token),
        "设备 ID 无效，请重新配对。"
    );
    anyhow::ensure!(
        roster.devices.iter().filter(|d| d.id == remote.id).count() == 1,
        "目标设备 ID 重复，请先检查设备列表。"
    );
    Ok(Some(remote))
}

// Never attach arguments, prompts, URLs, or credentials to a focus notification.
fn focus_notice(device: &str, tool: &str, monitor: Option<u64>) -> Option<Value> {
    let monitor = match tool {
        "cua_screenshot" => Some(monitor.unwrap_or(0)),
        "cua_mouse_action" => monitor,
        "cua_device_manage"
        | "cua_session_control"
        | "cua_click_element"
        | "cua_keyboard_action"
        | "cua_window_manage"
        | "cua_privacy_shield"
        | "cua_flight_log" => None,
        _ => return None,
    };
    let mut event = json!({
        "source": format!("mcp-{}", std::process::id()),
        "device": device,
        "action": tool,
    });
    if let Some(index) = monitor {
        event["monitor"] = json!(u8::try_from(index).ok()?);
    }
    Some(event)
}

// Stdio calls are serial. Bound the loopback notification so an unavailable
// desktop UI never holds a tool call open for the normal network timeout.
async fn report_focus(client: &Client, local_token: &str, event: Value) {
    let _ = client
        .post(format!("{LOCAL_DAEMON_BASE}/api/ai-focus"))
        .timeout(Duration::from_millis(120))
        .bearer_auth(local_token)
        .json(&event)
        .send()
        .await;
}

const VIEW_REQUIRED: &str = "无法获得远程桌面会话，请检查本机灵控版本、配对凭据和被控端信任状态。";
const PAUSED: &str =
    "AI 输入已暂停。请停止操作，勿自动重试或自行恢复。等待用户交还控制权后，先重新截图再继续任务。";
const SUSPENDED: &str = "被控端已挂起后台自动连接（可能由之前的停止、暂停超时或本机双击 Esc 触发）。请在主控端点击该设备的「观屏」并由被控端点击「允许 AI 控制」，或重启被控端灵控以恢复。";

#[derive(Deserialize)]
struct ViewGrant {
    ok: bool,
    session: Option<String>,
    error: Option<String>,
}

async fn approved_session(
    client: &Client,
    local_token: &str,
    remote: &RemoteDevice,
    explicit: Option<&str>,
    finish: bool,
) -> Result<Option<(String, bool)>> {
    // Only the authenticated local desktop broker can obtain a trusted
    // session. Never use a session from the model or forward one after a re-pair.
    let response = client
        .post(format!("{LOCAL_DAEMON_BASE}/api/view-key"))
        .timeout(Duration::from_secs(15))
        .bearer_auth(local_token)
        .json(&json!({"device":remote.id,"background":true,"finish":finish}))
        .send()
        .await
        .context(VIEW_REQUIRED)?;
    let status = response.status();
    let data = response.json::<Value>().await.context(VIEW_REQUIRED)?;
    if finish && status.is_success() && data["ok"] == true && data["finished"] == true {
        return Ok(None);
    }
    let v3 = data["v3"] == true;
    let grant = serde_json::from_value::<ViewGrant>(data).context(VIEW_REQUIRED)?;
    if grant.error.as_deref() == Some("被控端已暂停自动连接，请等待用户恢复") {
        anyhow::bail!(SUSPENDED);
    }
    anyhow::ensure!(!grant.error.as_deref().is_some_and(is_paused), PAUSED);
    anyhow::ensure!(status.is_success(), VIEW_REQUIRED);
    if !grant.ok {
        // Only expose messages generated by the local broker, never a remote body.
        let message = match grant.error.as_deref() {
            Some("鉴权失败，请检查远程开关和配对信息") => {
                "远程验证失败，请使用当前验证码重新配对，并检查被控端连接设置。"
            }
            Some("被控端未信任此主控，无法后台连接") => {
                "被控端尚未信任这台主控。可在被控端「免确认连接」中指定一次可信主控，或使用已有的人工授权观屏。"
            }
            Some("后台调用需要两端升级至 v0.17.2") => {
                "后台调用需要两端至少安装 v0.17.2。旧版仍可先在桌面观屏。"
            }
            Some("被控端仅允许观屏" | "被控端只同意观屏") => "被控端仅允许观屏。",
            Some("请先结束上一个观屏会话") => "另一台设备正在共享，未切换操作目标。",
            Some("被控端未允许后台连接或已在共享") => {
                "被控端当前不接受后台连接，请检查已有共享或暂停状态。"
            }
            Some("共享已结束，请检查被控端状态") => {
                "已停止共享，请等待用户恢复连接。"
            }
            Some("无法连接被控端，请检查网络") => "无法连接被控端，请检查网络。",
            _ => VIEW_REQUIRED,
        };
        anyhow::bail!(message);
    }
    Ok(Some((
        validate_grant(grant, remote, &load_roster()?, explicit)?,
        v3,
    )))
}

fn validate_grant(
    grant: ViewGrant,
    remote: &RemoteDevice,
    roster: &DeviceRoster,
    explicit: Option<&str>,
) -> Result<String> {
    let current = resolve_device(roster, explicit)?;
    anyhow::ensure!(
        current
            .is_some_and(|d| d.id == remote.id && d.url == remote.url && d.token == remote.token),
        "目标设备已变更。请用户重新确认共享，不要自动重试。"
    );
    grant
        .session
        .filter(|key| grant.ok && !key.trim().is_empty())
        .context(VIEW_REQUIRED)
}

fn contains_session(value: &Value, key: &str) -> bool {
    match value {
        Value::String(s) => s.contains(key),
        Value::Array(items) => items.iter().any(|item| contains_session(item, key)),
        Value::Object(map) => map.iter().any(|(name, v)| {
            name == "lingkong_session" || name.contains(key) || contains_session(v, key)
        }),
        _ => false,
    }
}

fn is_paused(message: &str) -> bool {
    [
        "人工接管",
        "人工礼让暂停",
        "AI 已暂停",
        "AI 输入已暂停",
        "人工控制中",
        "AI 保持暂停",
        "被控端已暂停",
        "安全熔断",
        "交还控制权",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

async fn desktop_call(client: &Client, mut req: Value, tool: &str) -> Result<Value> {
    let target = req
        .pointer_mut("/params/arguments")
        .and_then(Value::as_object_mut)
        .and_then(|args| args.remove("device"));
    let explicit = target
        .as_ref()
        .map(|value| value.as_str().context("设备 ID 必须为字符串"))
        .transpose()?;
    let roster = load_roster()?;
    let remote = resolve_device(&roster, explicit)?;
    let device = remote.map_or("local", |d| d.id.as_str());
    let monitor = req
        .pointer("/params/arguments/monitor")
        .map(|value| value.as_u64().context("无效的显示器编号。"))
        .transpose()?;
    let notice = focus_notice(device, tool, monitor).context("未知工具或显示器编号无效。")?;
    let local_token = ensure_local_daemon_running(client).await?;

    req.as_object_mut()
        .context("无效的 MCP 请求")?
        .remove("lingkong_session");
    let post = if let Some(d) = remote {
        let action = req
            .pointer("/params/arguments/action")
            .and_then(Value::as_str);
        let finish = tool == "cua_session_control" && action == Some("stop");
        let is_status = tool == "cua_session_control" && action == Some("status");
        let session_res = approved_session(client, &local_token, d, explicit, finish).await;
        let Some((grant, v3)) = (match session_res {
            Ok(v) => v,
            Err(err) if is_status => {
                let text = format!("远程设备 {} 当前不可直接操控：{}", d.id, err);
                return Ok(json!({
                    "jsonrpc": "2.0",
                    "id": req["id"],
                    "result": {
                        "isError": false,
                        "content": [{ "type": "text", "text": text }]
                    }
                }));
            }
            Err(err) => return Err(err),
        }) else {
            return Ok(
                json!({"jsonrpc":"2.0","id":req["id"],"result":{"isError":false,"content":[{"type":"text","text":"后台桌面会话已结束。"}]}}),
            );
        };
        report_focus(client, &local_token, notice).await;
        req["lingkong_session"] = Value::String(grant);
        if v3 {
            client
                .post(format!("{LOCAL_DAEMON_BASE}/api/view-mcp"))
                .bearer_auth(&local_token)
                .json(&json!({"device":d.id,"rpc":req}))
        } else {
            client
                .post(format!("{}/mcp", d.url))
                .bearer_auth(&d.token)
                .json(&req)
        }
    } else {
        report_focus(client, &local_token, notice).await;
        client
            .post(format!("{LOCAL_DAEMON_BASE}/mcp"))
            .bearer_auth(&local_token)
            .json(&req)
    };
    let response = post
        .header("X-LingKong-Caller", local_caller_name())
        .send()
        .await
        .context("无法连接目标设备，请检查连接状态。")?;
    let status = response.status();
    let value = response
        .json::<Value>()
        .await
        .context("目标设备没有返回有效的 MCP 响应。")?;
    if let Some(key) = req["lingkong_session"].as_str() {
        anyhow::ensure!(!contains_session(&value, key), "已拒绝包含会话凭据的响应。");
    }
    if !status.is_success() {
        let msg = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("目标设备拒绝了请求");
        anyhow::ensure!(!is_paused(msg), PAUSED);
        anyhow::bail!("HTTP {}: {}", status.as_u16(), msg);
    }
    if value.pointer("/result/isError").and_then(Value::as_bool) == Some(true)
        && value
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .is_some_and(is_paused)
    {
        anyhow::bail!(PAUSED);
    }
    Ok(value)
}

// SSH never enters desktop_call. No active device, view-session credential,
// or forwarded MCP request can select an SSH destination.
async fn ssh_tool_call(req: &Value, call: impl AsyncFnOnce(Value) -> Result<Value>) -> Value {
    let args = req
        .pointer("/params/arguments")
        .cloned()
        .unwrap_or(Value::Null);
    let (error, text) = match call(args).await {
        Ok(data) => (
            data["code"].as_i64().is_some_and(|code| code != 0),
            data.to_string(),
        ),
        Err(err) => (true, err.to_string()),
    };
    json!({
        "jsonrpc":"2.0", "id":req["id"],
        "result":{"isError":error,"content":[{"type":"text","text":text}]}
    })
}

// Keep blocking stdio off the command loop. The installer can now ask an
// idle MCP bridge to exit without killing a process by its executable name.
// Finish any in-flight command before dropping the channel.
fn next_command(
    input: &std::sync::mpsc::Receiver<String>,
    lock: &std::path::Path,
) -> Option<String> {
    use std::sync::mpsc::RecvTimeoutError;
    while !lock.try_exists().unwrap_or(true) {
        match input.recv_timeout(Duration::from_millis(250)) {
            Ok(line) => return (!lock.try_exists().unwrap_or(true)).then_some(line),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => continue,
        }
    }
    None
}

#[tokio::main]
async fn main() -> Result<()> {
    check_installation()?;
    let lock = update_lock()?;
    let mode = Mode::discover().await?;
    let client = Client::builder()
        .timeout(Duration::from_secs(45))
        .pool_max_idle_per_host(4)
        .tcp_nodelay(true)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .context("Failed to create HTTP client")?;

    let (tx, input) = std::sync::mpsc::sync_channel(0);
    std::thread::Builder::new()
        .name("mcp-input".into())
        .spawn(move || {
            for line in io::stdin()
                .lock()
                .lines()
                .map_while(std::result::Result::ok)
            {
                if tx.send(line).is_err() {
                    break;
                }
            }
        })?;
    let mut stdout = io::stdout();

    while let Some(line) = next_command(&input, &lock) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                writeln!(stdout, "{}", err_resp)?;
                stdout.flush()?;
                continue;
            }
        };

        let method = req
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let id = req.get("id").cloned();

        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }

        let out_msg = match method.as_str() {
            "initialize" => {
                let requested_ver = req
                    .pointer("/params/protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2024-11-05");
                let ver = match requested_ver {
                    "2025-03-26" | "2024-11-05" => requested_ver,
                    _ => "2024-11-05",
                };
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": ver,
                        "capabilities": {
                            "tools": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": "lingkong-mcp",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "resources/list" => {
                json!({ "jsonrpc": "2.0", "id": id, "result": { "resources": [] } })
            }
            "prompts/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "prompts": [] } }),
            // A static standalone catalog also lets MCP initialize before the
            // service starts. Calls always verify the live service and grant.
            "tools/list" if mode == Mode::Web => json!({
                "jsonrpc": "2.0", "id": id, "result": { "tools": [ssh::schema()] }
            }),
            "tools/list" => {
                match ensure_local_daemon_running(&client).await {
                    Ok(token) => {
                        match client
                            .post(format!("{LOCAL_DAEMON_BASE}/mcp"))
                            .bearer_auth(&token)
                            .json(&req)
                            .send()
                            .await
                        {
                            Ok(resp) => match resp.json::<Value>().await {
                                Ok(mut val) => {
                                    if let Some(arr) = val
                                        .pointer_mut("/result/tools")
                                        .and_then(Value::as_array_mut)
                                    {
                                        // Inject optional `device` routing parameter into every tool
                                        for tool in arr.iter_mut() {
                                            if let Some(props) = tool
                                                .pointer_mut("/inputSchema/properties")
                                                .and_then(Value::as_object_mut)
                                            {
                                                props.insert(
                                                    "device".to_string(),
                                                    json!({
                                                        "type": "string",
                                                        "description": "可选：指定执行该指令的设备 ID 或别名（'local' 为本机，省略则使用当前激活设备）"
                                                    }),
                                                );
                                            }
                                        }
                                        arr.push(device_manage_tool_schema());
                                        if ssh::available().await {
                                            arr.push(ssh::schema());
                                        }
                                    }
                                    val
                                }
                                Err(e) => json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "error": { "code": -32603, "message": format!("Invalid daemon JSON: {}", e) }
                                }),
                            },
                            Err(e) => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": { "code": -32603, "message": format!("Daemon request failed: {}", e) }
                            }),
                        }
                    }
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32000, "message": e.to_string() }
                    }),
                }
            }
            "tools/call" => {
                let tool_name = req
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if tool_name == "lingkong_ssh" {
                    ssh_tool_call(&req, async |args| {
                        mode.call(args, read_local_auth_token).await
                    })
                    .await
                } else if mode == Mode::Web {
                    json!({
                        "jsonrpc":"2.0", "id":id,
                        "error":{"code":-32602, "message":"Web 模式仅支持 lingkong_ssh。"}
                    })
                } else if tool_name == "cua_device_manage" {
                    let args = req
                        .pointer("/params/arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let res = handle_device_manage(&client, &args).await;
                    json!({ "jsonrpc": "2.0", "id": id, "result": res })
                } else {
                    match desktop_call(&client, req, &tool_name).await {
                        Ok(response) => response,
                        Err(e) => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": e.to_string() }],
                                "isError": true
                            }
                        }),
                    }
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {}", method) }
            }),
        };

        writeln!(stdout, "{}", serde_json::to_string(&out_msg)?)?;
        stdout.flush()?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ssh_tools_call_never_uses_view_grants_or_remote_routing() {
        let request = json!({"jsonrpc":"2.0","id":7,"method":"tools/call",
            "params":{"name":"lingkong_ssh","arguments":{"action":"status"}},
            "lingkong_session":"unused"});
        let response = ssh_tool_call(&request, async |args| {
            assert_eq!(args, json!({"action":"status"}));
            Ok(json!({"ok":true,"phase":"manual"}))
        })
        .await;
        assert_eq!(response["id"], 7);
        assert_eq!(response["result"]["isError"], false);
        assert!(!response.to_string().contains("unused"));
        let response = ssh_tool_call(&request, async |_| anyhow::bail!("已暂停")).await;
        assert_eq!(response["result"]["isError"], true);
        assert_eq!(response["result"]["content"][0]["text"], "已暂停");
        let response = ssh_tool_call(&request, async |_| {
            Ok(json!({"ok":true,"task":"disk","code":124,"output":"partial"}))
        })
        .await;
        assert_eq!(response["result"]["isError"], true);
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("partial")
        );
    }

    #[test]
    fn install_lock_stops_reading_before_queued_commands() {
        let lock = std::env::temp_dir().join(format!("lk-mcp-update-{}.lock", std::process::id()));
        let (tx, input) = std::sync::mpsc::channel();
        tx.send("first".into()).unwrap();
        assert_eq!(next_command(&input, &lock).as_deref(), Some("first"));
        let marker = std::fs::File::create_new(&lock).unwrap();
        tx.send("stale".into()).unwrap();
        drop(tx);
        let command = next_command(&input, &lock);
        drop(marker);
        std::fs::remove_file(lock).unwrap();
        assert_eq!(command, None);
    }

    fn device(id: &str, name: &str) -> RemoteDevice {
        RemoteDevice {
            id: id.into(),
            name: name.into(),
            url: format!("https://{id}.invalid"),
            token: String::from("test-only"),
            note: String::new(),
        }
    }

    #[test]
    fn device_override_and_clear_follow_the_actual_target() {
        let roster = DeviceRoster {
            active_device_id: "first".into(),
            devices: vec![device("first", "First"), device("second", "Other")],
        };
        assert_eq!(resolve_device(&roster, None).unwrap().unwrap().id, "first");
        assert_eq!(
            resolve_device(&roster, Some(" other "))
                .unwrap()
                .unwrap()
                .id,
            "second"
        );
        assert_eq!(
            resolve_device(&roster, Some("second")).unwrap().unwrap().id,
            "second"
        );
        assert!(resolve_device(&roster, Some("local")).unwrap().is_none());
        assert!(resolve_device(&roster, Some("unknown")).is_err());
        assert!(resolve_device(&roster, Some("")).is_err());
    }

    #[test]
    fn invalid_or_ambiguous_targets_cannot_receive_a_session() {
        let roster = DeviceRoster {
            active_device_id: "first".into(),
            devices: vec![device("first", "Alias"), device("first", "Other")],
        };
        assert!(resolve_device(&roster, None).is_err());
        assert!(resolve_device(&roster, Some("Alias")).is_err());
        assert!(!valid_device_id("local", "test-only"));
        assert!(!valid_device_id("test-only", "test-only"));
        assert!(!valid_device_id("invalid/path", "test-only"));
    }

    #[test]
    fn focus_never_exposes_arguments_or_unknown_commands() {
        let event = focus_notice("dev-1", "cua_keyboard_action", Some(3)).unwrap();
        assert_eq!(
            event,
            json!({
                "source": format!("mcp-{}",std::process::id()),
                "device": "dev-1",
                "action":"cua_keyboard_action",
            })
        );
        assert_eq!(
            focus_notice("local", "cua_screenshot", None).unwrap()["monitor"],
            0
        );
        assert_eq!(
            focus_notice("dev-1", "cua_screenshot", Some(1)).unwrap()["monitor"],
            1
        );
        assert!(focus_notice("dev-1", "unrecognized", None).is_none());
        assert!(focus_notice("dev-1", "cua_screenshot", Some(u64::MAX)).is_none());
    }

    #[test]
    fn require_current_approved_grant_and_original_endpoint() {
        let remote = device("dev-1", "example");
        let mut roster = DeviceRoster {
            devices: vec![remote.clone()],
            active_device_id: remote.id.clone(),
        };
        let grant = || ViewGrant {
            ok: true,
            session: Some("example".into()),
            error: None,
        };
        assert!(validate_grant(grant(), &remote, &roster, None).is_ok());
        assert!(
            validate_grant(
                ViewGrant {
                    ok: false,
                    ..grant()
                },
                &remote,
                &roster,
                None
            )
            .is_err()
        );
        assert!(
            validate_grant(
                ViewGrant {
                    session: None,
                    ..grant()
                },
                &remote,
                &roster,
                None
            )
            .is_err()
        );
        roster.active_device_id = "local".into();
        assert!(validate_grant(grant(), &remote, &roster, None).is_err());
        assert!(validate_grant(grant(), &remote, &roster, Some("example")).is_ok());
        roster.active_device_id = remote.id.clone();
        roster.devices[0].token.clear();
        assert!(validate_grant(grant(), &remote, &roster, None).is_err());
        roster.devices[0].token = remote.token.clone();
        roster.devices[0].url = String::from("https://other.invalid");
        assert!(validate_grant(grant(), &remote, &roster, None).is_err());
        roster.devices.clear();
        assert!(validate_grant(grant(), &remote, &roster, None).is_err());
    }

    #[test]
    fn handoff_is_a_pause_not_a_retry() {
        assert!(is_paused("人工接管或 AI 已暂停，请等待交还后重新截图"));
        assert!(is_paused("安全熔断"));
        assert!(!is_paused("交还后请先重新截图，再根据新画面继续操作"));
        assert!(contains_session(
            &json!({"result":{"content":[{"text":"value of grant-value"}]}}),
            "grant-value"
        ));
        assert!(contains_session(
            &json!({"result":{"lingkong_session":"redacted"}}),
            "grant-value"
        ));
        assert!(!contains_session(
            &json!({"result":{"content":[{"text":"OK"}]}}),
            "grant-value"
        ));
    }
}
