use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LOCAL_DAEMON_BASE: &str = "http://127.0.0.1:19828";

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

fn load_roster() -> DeviceRoster {
    fs::read_to_string(app_data_dir().join("devices.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<DeviceRoster>(&s).ok())
        .unwrap_or_default()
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
        "description": "多设备互联管理：支持通过「识别码 + 6位数字临时验证码」一键连接远程电脑（action='connect'），也支持列出设备、切换目标、测速或移除设备。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "connect", "use", "add", "remove", "ping"],
                    "description": "connect 通过识别码+6位验证码连接并切换目标，list 列出设备，use 切换目标，add 添加设备，remove 移除，ping 测速"
                },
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
    let mut roster = load_roster();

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
                let _ = save_roster(&roster);
                (
                    false,
                    "已切换默认控制目标为：本机 (local)".into(),
                    json!({ "active_device_id": "local" }),
                )
            } else if let Some(dev) = roster
                .devices
                .iter()
                .find(|d| d.id == target || d.name.eq_ignore_ascii_case(target))
                .cloned()
            {
                roster.active_device_id = dev.id.clone();
                let _ = save_roster(&roster);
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
                    Err(anyhow::anyhow!("请先在设备互联中设置中继地址"))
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
                    let _ = save_roster(&roster);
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
            let _ = save_roster(&roster);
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
                        let body: Value = resp.json().await.unwrap_or_default();
                        (
                            code != 200,
                            format!("远程设备「{}」响应 HTTP {} ({} ms)", dev.name, code, ms),
                            json!({ "device": dev.name, "status_code": code, "latency_ms": ms, "detail": body }),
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

    json!({
        "content": [{
            "type": "text",
            "text": format!("{}\n{}", text, serde_json::to_string_pretty(&data).unwrap_or_default())
        }],
        "isError": is_err
    })
}

async fn resolve_target_endpoint(
    client: &Client,
    explicit_device: Option<&str>,
) -> Result<(String, String, bool)> {
    let roster = load_roster();
    let target = explicit_device
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(&roster.active_device_id);

    if target.eq_ignore_ascii_case("local") || target == "本机" {
        let token = ensure_local_daemon_running(client).await?;
        return Ok((LOCAL_DAEMON_BASE.to_string(), token, false));
    }

    if let Some(dev) = roster
        .devices
        .iter()
        .find(|d| d.id == target || d.name.eq_ignore_ascii_case(target))
    {
        return Ok((dev.url.clone(), dev.token.clone(), true));
    }

    anyhow::bail!(
        "未找到目标设备「{}」，请先在灵控「设备互联」添加该设备或切回 local。",
        target
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    let client = Client::builder()
        .timeout(Duration::from_secs(45))
        .pool_max_idle_per_host(4)
        .tcp_nodelay(true)
        .no_proxy()
        .build()
        .context("Failed to create HTTP client")?;

    let _ = ensure_local_daemon_running(&client).await;

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let mut req: Value = match serde_json::from_str(trimmed) {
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
                            "version": "0.5.0"
                        }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "resources/list" => {
                json!({ "jsonrpc": "2.0", "id": id, "result": { "resources": [] } })
            }
            "prompts/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "prompts": [] } }),
            "tools/list" => {
                match resolve_target_endpoint(&client, Some("local")).await {
                    Ok((base, token, _)) => {
                        match client
                            .post(format!("{}/mcp", base))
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
                if tool_name == "cua_device_manage" {
                    let args = req
                        .pointer("/params/arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let res = handle_device_manage(&client, &args).await;
                    json!({ "jsonrpc": "2.0", "id": id, "result": res })
                } else {
                    let explicit_device = req
                        .pointer_mut("/params/arguments")
                        .and_then(Value::as_object_mut)
                        .and_then(|map| map.remove("device"))
                        .and_then(|v| v.as_str().map(|s| s.to_string()));

                    match resolve_target_endpoint(&client, explicit_device.as_deref()).await {
                        Err(e) => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": e.to_string() }],
                                "isError": true
                            }
                        }),
                        Ok((base, token, _is_remote)) => {
                            match client
                                .post(format!("{}/mcp", base))
                                .bearer_auth(&token)
                                .header("X-LingKong-Caller", local_caller_name())
                                .json(&req)
                                .send()
                                .await
                            {
                                Ok(resp) => {
                                    let status = resp.status();
                                    match resp.json::<Value>().await {
                                        Ok(val) => {
                                            if !status.is_success() {
                                                let msg = val
                                                    .get("error")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("远程设备拒绝了请求");
                                                json!({
                                                    "jsonrpc": "2.0",
                                                    "id": id,
                                                    "result": {
                                                        "content": [{ "type": "text", "text": format!("HTTP {}: {}", status.as_u16(), msg) }],
                                                        "isError": true
                                                    }
                                                })
                                            } else {
                                                val
                                            }
                                        }
                                        Err(e) => json!({
                                            "jsonrpc": "2.0",
                                            "id": id,
                                            "error": { "code": -32603, "message": format!("Invalid response JSON: {}", e) }
                                        }),
                                    }
                                }
                                Err(e) => json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {
                                        "content": [{ "type": "text", "text": format!("无法连接目标设备 ({}): {}", base, e) }],
                                        "isError": true
                                    }
                                }),
                            }
                        }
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
