use anyhow::{Context, Result, bail};
use base64::Engine;
use lingkong_mcp::ssh::{self, DESKTOP_BASE as LOCAL_DAEMON_BASE, Mode};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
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
    "local".into()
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

fn read_local_token() -> Option<String> {
    fs::read_to_string(app_data_dir().join("auth.token"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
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

fn resolve_relay_url(override_url: Option<&str>) -> Result<String> {
    override_url
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .or_else(read_relay_url)
        .filter(|s| !s.is_empty())
        .context("请先在「系统设置 → 中继与连接」中设置中继地址，或使用 --relay <URL>")
}

fn load_roster() -> Result<DeviceRoster> {
    match fs::read_to_string(app_data_dir().join("devices.json")) {
        Ok(raw) => serde_json::from_str(&raw).context("设备列表无效，已停止调用。"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DeviceRoster::default()),
        Err(e) => Err(e).context("无法读取设备列表，已停止调用。"),
    }
}

fn save_roster(r: &DeviceRoster) -> Result<()> {
    fs::write(
        app_data_dir().join("devices.json"),
        serde_json::to_string_pretty(r)?,
    )?;
    Ok(())
}

fn normalize_code(raw: &str) -> String {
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

fn local_caller_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "LingKong-CLI".into())
}

async fn ensure_local_daemon(client: &Client) -> Result<String> {
    if client
        .get(format!("{}/api/ping", LOCAL_DAEMON_BASE))
        .timeout(Duration::from_millis(400))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
    {
        if let Some(tok) = read_local_token() {
            return Ok(tok);
        }
    }
    check_installation()?;
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let gui = dir.join("lingkong.exe");
            if gui.exists() {
                let _ = Command::new(gui)
                    .arg("--background")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                for _ in 0..30 {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    if client
                        .get(format!("{}/api/ping", LOCAL_DAEMON_BASE))
                        .timeout(Duration::from_millis(400))
                        .send()
                        .await
                        .map(|r| r.status().is_success())
                        .unwrap_or(false)
                    {
                        if let Some(tok) = read_local_token() {
                            return Ok(tok);
                        }
                    }
                }
            }
        }
    }
    bail!("无法连接本机 LingKong 守护进程，请确认 lingkong.exe 已安装或启动。")
}

struct GlobalOpts {
    code: Option<String>,
    pin: Option<String>,
    device: Option<String>,
    relay: Option<String>,
    json_out: bool,
}

const VIEW_REQUIRED: &str =
    "请先在灵控 Desktop 打开该设备的观屏，等画面就绪后再执行远程命令。";

fn saved_target<'a>(
    roster: &'a DeviceRoster,
    explicit: Option<&str>,
) -> Result<Option<&'a RemoteDevice>> {
    let target = explicit.unwrap_or(&roster.active_device_id).trim();
    if target.eq_ignore_ascii_case("local") || target == "本机" {
        return Ok(None);
    }
    let norm = normalize_code(target);
    let mut matches = roster
        .devices
        .iter()
        .filter(|d| d.id.eq_ignore_ascii_case(target) || d.id.eq_ignore_ascii_case(&norm));
    let d = if let Some(found) = matches.next() {
        anyhow::ensure!(
            matches.next().is_none(),
            "目标设备 ID 重复，请检查设备列表。"
        );
        found
    } else {
        anyhow::ensure!(explicit.is_some(), "当前设备已不可用，请重新选择设备。");
        let mut aliases = roster
            .devices
            .iter()
            .filter(|d| d.name.eq_ignore_ascii_case(target));
        let found = aliases.next().context("未找到设备，请先连接该设备。")?;
        anyhow::ensure!(aliases.next().is_none(), "别名重复，请指定设备 ID。");
        found
    };
    anyhow::ensure!(
        !d.id.is_empty() && !d.id.eq_ignore_ascii_case("local") && d.id != "本机",
        "无效的远程设备 ID。"
    );
    Ok(Some(d))
}

async fn resolve_endpoint(client: &Client, opts: &GlobalOpts) -> Result<RemoteDevice> {
    if let Some(raw_code) = opts.code.as_deref() {
        let code = normalize_code(raw_code);
        anyhow::ensure!(
            !code.is_empty() && !code.eq_ignore_ascii_case("local") && code != "本机",
            "无效的远程识别码。"
        );
        let pin = opts
            .pin
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .context("使用 --code 远控设备时必须同时提供 --pin <6位验证码>")?;
        let relay = resolve_relay_url(opts.relay.as_deref())?;
        return Ok(RemoteDevice {
            url: format!("{relay}/relay/{code}"),
            token: pin.trim().to_string(),
            name: code.clone(),
            id: code,
            note: String::new(),
        });
    }

    let roster = load_roster()?;
    if let Some(remote) = saved_target(&roster, opts.device.as_deref())? {
        return Ok(remote.clone());
    }
    Ok(RemoteDevice {
        id: "local".into(),
        name: "local".into(),
        url: LOCAL_DAEMON_BASE.into(),
        token: ensure_local_daemon(client).await?,
        note: String::new(),
    })
}

// A code can identify different machines on different relays. Never forward
// the desktop's grant to an arbitrary --relay, or after a re-pair or switch.
fn check_view_target(
    roster: &DeviceRoster,
    opts: &GlobalOpts,
    remote: &RemoteDevice,
) -> Result<()> {
    let target = if opts.code.is_some() {
        Some(remote.id.as_str())
    } else {
        opts.device.as_deref()
    };
    let current = saved_target(roster, target)
        .ok()
        .flatten()
        .context(VIEW_REQUIRED)?;
    anyhow::ensure!(
        current.id == remote.id
            && current.url == remote.url
            && current.token == remote.token
            && roster.devices.iter().filter(|d| d.id == remote.id).count() == 1,
        VIEW_REQUIRED
    );
    Ok(())
}

#[derive(Deserialize)]
struct ViewGrant {
    ok: bool,
    session: Option<String>,
    error: Option<String>,
}

impl ViewGrant {
    fn approved(self) -> Result<String> {
        if self
            .error
            .as_deref()
            .is_some_and(|e| e.contains("暂停") || e.contains("接管"))
        {
            bail!("AI 输入已暂停，请等待用户交还控制权后重新截图。");
        }
        self.session
            .filter(|key| self.ok && !key.trim().is_empty())
            .context(VIEW_REQUIRED)
    }
}

async fn approved_session(
    client: &Client,
    opts: &GlobalOpts,
    remote: &RemoteDevice,
) -> Result<String> {
    check_view_target(&load_roster()?, opts, remote)?;
    let local_token = read_local_token().context(VIEW_REQUIRED)?;
    let response = client
        .post(format!("{LOCAL_DAEMON_BASE}/api/view-key"))
        .timeout(Duration::from_secs(15))
        .bearer_auth(local_token)
        .json(&json!({"device": remote.id}))
        .send()
        .await
        .context(VIEW_REQUIRED)?;
    let status = response.status();
    let key = response
        .json::<ViewGrant>()
        .await
        .context(VIEW_REQUIRED)?
        .approved()?;
    anyhow::ensure!(status.is_success(), VIEW_REQUIRED);
    check_view_target(&load_roster()?, opts, remote)?;
    Ok(key)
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

async fn call_cua_tool(
    client: &Client,
    opts: &GlobalOpts,
    tool_name: &str,
    arguments: Value,
) -> Result<Value> {
    let endpoint = resolve_endpoint(client, opts).await?;
    let mut payload = json!({ "name": tool_name, "arguments": arguments });
    if endpoint.id != "local" {
        payload["lingkong_session"] =
            Value::String(approved_session(client, opts, &endpoint).await?);
    }
    let resp = client
        .post(format!("{}/api/call", endpoint.url))
        .bearer_auth(&endpoint.token)
        .header("X-LingKong-Caller", local_caller_name())
        .json(&payload)
        .send()
        .await
        .with_context(|| format!("请求目标设备 [{}] 失败", endpoint.name))?;

    let status = resp.status();
    let val: Value = resp.json().await.context("解析返回 JSON 失败")?;
    if let Some(key) = payload["lingkong_session"].as_str() {
        anyhow::ensure!(!contains_session(&val, key), "已拒绝包含会话凭据的响应。");
    }
    if !status.is_success() || val["ok"] == false || val["is_error"] == true {
        let msg = val["error"]
            .as_str()
            .or_else(|| val["text"].as_str())
            .unwrap_or("请求被拒绝");
        bail!("设备 [{}] 执行失败: {}", endpoint.name, msg);
    }
    Ok(val)
}

fn print_help() {
    println!(
        r#"LingKong 灵控命令行工具 (v{})

用法:
  lingkong-cli [--json] web status                          检查本机 Web 服务
  lingkong-cli [--json] ssh status                          查看 SSH 会话状态和当前 AI 授权标识
  lingkong-cli [--json] ssh run <task> --grant <授权标识>   只读任务 uptime、memory、disk、load

SSH 仅使用本机面板单独授权的会话，不接受桌面设备或中继参数。
Linux 和 Termux 使用 lingkongd。Windows 同时运行两个服务时可用 LINGKONG_MODE=web 指定 Web。
"#,
        env!("CARGO_PKG_VERSION")
    );
    if !cfg!(windows) || std::env::var_os("LINGKONG_MODE").is_some_and(|s| s == "web") {
        return;
    }
    println!(
        r#"Windows Desktop 操作
  lingkong-cli [全局选项] <子命令> [参数...]

全局选项:
  --code <识别码>        指定中继设备（支持六位数字），控制时须与 Desktop 观屏设备一致
  --pin <6位验证码>      配合 --code 使用的 6 位数字临时验证码（或长期密钥）
  --device <目标>        指定已保存的设备 ID/别名，或 local（本机）
  --relay <URL>          指定中继地址，省略时读取本机设置
  --json                 以纯 JSON 格式输出结果（便于脚本与 Agent 解析）

远程桌面操作前，请在灵控 Desktop 中打开目标设备的观屏并等待被控端同意。

常用子命令:
  status                                  查看本机识别码、6位临时验证码、中继状态与当前目标
  refresh-pin                             立即刷新本机 6 位数字临时验证码
  connect <识别码> <6位验证码> [--name N]  连接远端设备并设为当前默认控制目标
  devices                                 列出本机与所有已保存的远程设备
  use <local|识别码|别名>                  切换当前默认控制目标设备
  remove <识别码|ID>                      从设备簿移除指定设备
  ping                                    探测目标设备连通性与往返延迟
  screenshot [--out 图.webp] [--overlay none|grid|som] [--region x,y,w,h]
  mouse <move|click|double-click|right-click|drag|scroll> [x y] [--space screen|image|normalized_1000]
  click-tag <编号> [--button left|right|double]
  type "<文本内容>"                        向焦点窗口输入中英文/Emoji 文本
  hotkey <键1> [键2 ...]                   发送组合快捷键（如 lingkong-cli hotkey ctrl s）
  windows [list|focus|minimize|maximize] [关键词]
  session <start|thinking|pause|resume|stop|status> [--text "说明"]
  privacy <list|add|remove|on|off> [关键词]

示例:
  lingkong-cli status
  lingkong-cli --code <识别码> --pin <验证码> screenshot --out remote.webp --overlay som
  lingkong-cli connect <识别码> <验证码> --name 公司台式机
  lingkong-cli mouse click 500 500 --space normalized_1000
  lingkong-cli type "你好，来自灵控 CLI"
"#
    );
}

fn check_local_options(opts: &GlobalOpts) -> Result<()> {
    anyhow::ensure!(
        opts.device.is_none() && opts.code.is_none() && opts.pin.is_none() && opts.relay.is_none(),
        "Web 和 SSH 命令仅可访问本机服务，不能指定桌面设备或中继参数。"
    );
    Ok(())
}

fn ssh_args(opts: &GlobalOpts, args: &[String]) -> Result<Value> {
    check_local_options(opts)?;
    match args {
        [status] if status == "status" => Ok(json!({"action":"status"})),
        [run, task, flag, grant] if run == "run" && flag == "--grant" => {
            Ok(json!({"action":"run","task":task,"grant":grant}))
        }
        _ => bail!("用法为 ssh status 或 ssh run <uptime|memory|disk|load> --grant <授权标识>"),
    }
}

fn take_opt_val(args: &[String], idx: &mut usize, flag: &str) -> Result<String> {
    if *idx + 1 >= args.len() {
        bail!("参数 {} 缺少取值", flag);
    }
    *idx += 1;
    Ok(args[*idx].clone())
}

#[tokio::main]
async fn main() -> Result<()> {
    check_installation()?;
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(
        raw_args.first().map(String::as_str),
        Some("-V" | "--version")
    ) {
        println!("lingkong-cli {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if raw_args.is_empty() || matches!(raw_args[0].as_str(), "-h" | "--help" | "help") {
        print_help();
        return Ok(());
    }

    let mut opts = GlobalOpts {
        code: None,
        pin: None,
        device: None,
        relay: None,
        json_out: false,
    };

    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--code" => opts.code = Some(take_opt_val(&raw_args, &mut i, "--code")?),
            "--pin" => opts.pin = Some(take_opt_val(&raw_args, &mut i, "--pin")?),
            "--device" => opts.device = Some(take_opt_val(&raw_args, &mut i, "--device")?),
            "--relay" => opts.relay = Some(take_opt_val(&raw_args, &mut i, "--relay")?),
            "--json" => opts.json_out = true,
            _ => rest.push(raw_args[i].clone()),
        }
        i += 1;
    }

    if rest.is_empty() {
        print_help();
        return Ok(());
    }

    let cmd = rest[0].as_str();
    let sub = &rest[1..];

    if cmd == "web" {
        check_local_options(&opts)?;
        anyhow::ensure!(
            matches!(sub, [status] if status == "status"),
            "用法为 web status"
        );
        match ssh::web_status().await {
            Ok(info) if opts.json_out => println!("{info}"),
            Ok(info) => println!(
                "灵控 Web 服务在线  {}  v{}",
                ssh::WEB_BASE,
                info["version"]
                    .as_str()
                    .unwrap_or("unknown")
                    .escape_default()
            ),
            Err(err) => {
                if opts.json_out {
                    println!(
                        "{}",
                        json!({"mode":"web", "url":ssh::WEB_BASE, "status":"offline", "error":err.to_string()})
                    );
                }
                return Err(err);
            }
        }
        return Ok(());
    }
    let mode = Mode::discover().await?;
    if cmd == "ssh" {
        let args = ssh_args(&opts, sub)?;
        let response = mode.call(args, read_local_token).await?;
        if opts.json_out {
            println!("{response}");
        } else {
            // JSON escaping prevents terminal controls in remote output.
            println!("{}", serde_json::to_string_pretty(&response)?);
        }
        anyhow::ensure!(
            response["code"].as_i64().unwrap_or(0) == 0,
            "SSH 任务返回非零退出码。"
        );
        return Ok(());
    }
    anyhow::ensure!(
        mode == Mode::Desktop,
        "Web 模式仅支持 web status、ssh status 和 ssh run。远程桌面命令需要 Windows Desktop。"
    );

    let client = Client::builder()
        .timeout(Duration::from_secs(45))
        .pool_max_idle_per_host(4)
        .tcp_nodelay(true)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()?;

    match cmd {
        "status" => {
            let tok = ensure_local_daemon(&client).await?;
            let info: Value = client
                .get(format!("{}/api/remote/info", LOCAL_DAEMON_BASE))
                .bearer_auth(&tok)
                .send()
                .await?
                .json()
                .await?;
            let roster = load_roster()?;
            if opts.json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "local": info, "roster": roster }))?
                );
            } else {
                println!("LingKong 灵控 v{}", env!("CARGO_PKG_VERSION"));
                println!(
                    "  本机识别码   : {}",
                    info["device_id"].as_str().unwrap_or("-")
                );
                println!(
                    "  6位临时验证码: {}",
                    info["temp_pin"].as_str().unwrap_or("-")
                );
                println!(
                    "  公网中继状态 : {} ({})",
                    if info["relay_connected"].as_bool().unwrap_or(false) {
                        "已在线"
                    } else {
                        "未连接"
                    },
                    info["relay_url"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("未配置")
                );
                println!("  当前控制目标 : {}", roster.active_device_id);
            }
        }
        "refresh-pin" => {
            let tok = ensure_local_daemon(&client).await?;
            let info: Value = client
                .post(format!("{}/api/remote/refresh-pin", LOCAL_DAEMON_BASE))
                .bearer_auth(&tok)
                .send()
                .await?
                .json()
                .await?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&info)?);
            } else {
                println!(
                    "已刷新 6 位临时验证码: {} (识别码: {})",
                    info["temp_pin"].as_str().unwrap_or("-"),
                    info["device_id"].as_str().unwrap_or("-")
                );
            }
        }
        "connect" => {
            if sub.len() < 2 {
                bail!("用法: lingkong-cli connect <识别码> <6位验证码> [--name 别名]");
            }
            let code = normalize_code(&sub[0]);
            let pin = sub[1].trim().to_string();
            let mut alias = code.clone();
            let mut j = 2;
            while j < sub.len() {
                if sub[j] == "--name" && j + 1 < sub.len() {
                    alias = sub[j + 1].clone();
                    j += 2;
                } else {
                    j += 1;
                }
            }
            let relay = resolve_relay_url(opts.relay.as_deref())?;
            let url = format!("{}/relay/{}", relay, code);

            // Live ping test before saving
            let t0 = Instant::now();
            let resp = client
                .get(format!("{}/api/health", url))
                .bearer_auth(&pin)
                .header("X-LingKong-Caller", local_caller_name())
                .timeout(Duration::from_secs(6))
                .send()
                .await
                .with_context(|| format!("连接远程设备 {} 失败", code))?;
            let status = resp.status();
            if !status.is_success() {
                let err_txt = resp.text().await.unwrap_or_default();
                bail!("连接被拒绝 (HTTP {}): {}", status.as_u16(), err_txt);
            }
            let ms = t0.elapsed().as_millis();

            let mut roster = load_roster()?;
            roster.devices.retain(|d| d.id != code && d.url != url);
            roster.devices.push(RemoteDevice {
                id: code.clone(),
                name: alias.clone(),
                url: url.clone(),
                token: pin,
                note: String::new(),
            });
            roster.active_device_id = code.clone();
            save_roster(&roster)?;

            if opts.json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true, "device_id": code, "name": alias, "url": url, "latency_ms": ms
                    }))?
                );
            } else {
                println!(
                    "已连接远程设备「{}」({})，延迟 {} ms，并设为当前默认控制目标！",
                    alias, code, ms
                );
            }
        }
        "devices" => {
            let roster = load_roster()?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&roster)?);
            } else {
                println!("当前控制目标: {}", roster.active_device_id);
                println!("  * local  (本机 127.0.0.1:19828)");
                for d in &roster.devices {
                    let mark = if d.id == roster.active_device_id {
                        " [当前]"
                    } else {
                        ""
                    };
                    println!("  - {:<12} {} ({}){}", d.id, d.name, d.url, mark);
                }
            }
        }
        "use" => {
            let target = sub.first().context("请提供设备 ID、别名或 local")?;
            let mut roster = load_roster()?;
            if target.eq_ignore_ascii_case("local") || target == "本机" {
                roster.active_device_id = "local".into();
                save_roster(&roster)?;
                println!("已切换控制目标为: local (本机)");
            } else {
                let found = saved_target(&roster, Some(target))?
                    .context("未找到设备")?
                    .clone();
                roster.active_device_id = found.id.clone();
                save_roster(&roster)?;
                println!("已切换控制目标为: {} ({})", found.name, found.id);
            }
        }
        "remove" => {
            let target = sub.first().context("请提供要移除的设备 ID 或别名")?;
            let mut roster = load_roster()?;
            let norm = normalize_code(target);
            roster.devices.retain(|d| {
                !d.id.eq_ignore_ascii_case(target)
                    && !d.id.eq_ignore_ascii_case(&norm)
                    && !d.name.eq_ignore_ascii_case(target)
            });
            if roster.active_device_id.eq_ignore_ascii_case(target)
                || roster.active_device_id.eq_ignore_ascii_case(&norm)
            {
                roster.active_device_id = "local".into();
            }
            save_roster(&roster)?;
            println!("已移除设备: {}", target);
        }
        "ping" => {
            let RemoteDevice {
                url: base,
                token,
                name: label,
                ..
            } = resolve_endpoint(&client, &opts).await?;
            let t0 = Instant::now();
            let resp = client
                .get(format!("{}/api/health", base))
                .bearer_auth(&token)
                .header("X-LingKong-Caller", local_caller_name())
                .timeout(Duration::from_secs(6))
                .send()
                .await?;
            let ms = t0.elapsed().as_millis();
            let code = resp.status().as_u16();
            let ok = resp.status().is_success();
            let body: Value = resp.json().await.unwrap_or_default();
            if opts.json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({ "ok": ok, "device": label, "status": code, "latency_ms": ms, "detail": body })
                    )?
                );
            } else {
                println!("设备 [{}] 响应 HTTP {} ({} ms)", label, code, ms);
            }
            if !ok {
                bail!("Ping 失败: HTTP {}", code);
            }
        }
        "screenshot" => {
            let mut out_path: Option<String> = None;
            let mut overlay = "none".to_string();
            let mut format = "jpeg".to_string();
            let mut draw_cursor = true;
            let mut monitor: u64 = 0;
            let mut max_width: u64 = 1280;
            let mut quality: u8 = 75;
            let mut region: Option<Value> = None;

            let mut j = 0;
            while j < sub.len() {
                match sub[j].as_str() {
                    "--out" | "-o" => {
                        let p = take_opt_val(sub, &mut j, "--out")?;
                        let lower = p.to_lowercase();
                        if lower.ends_with(".png") {
                            format = "png".into();
                        } else if lower.ends_with(".webp") {
                            format = "webp".into();
                        }
                        out_path = Some(p);
                    }
                    "--overlay" => overlay = take_opt_val(sub, &mut j, "--overlay")?,
                    "--format" => format = take_opt_val(sub, &mut j, "--format")?,
                    "--quality" => quality = take_opt_val(sub, &mut j, "--quality")?.parse()?,
                    "--no-cursor" => draw_cursor = false,
                    "--monitor" => monitor = take_opt_val(sub, &mut j, "--monitor")?.parse()?,
                    "--max-width" => {
                        max_width = take_opt_val(sub, &mut j, "--max-width")?.parse()?
                    }
                    "--region" => {
                        let r = take_opt_val(sub, &mut j, "--region")?;
                        let parts: Vec<i32> =
                            r.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                        if parts.len() != 4 {
                            bail!("--region 格式应为 x,y,w,h");
                        }
                        region = Some(
                            json!({ "x": parts[0], "y": parts[1], "width": parts[2], "height": parts[3] }),
                        );
                    }
                    _ => {}
                }
                j += 1;
            }

            let mut args = json!({
                "monitor": monitor,
                "format": format,
                "max_width": max_width,
                "quality": quality,
                "draw_cursor": draw_cursor,
                "overlay": overlay,
            });
            if let Some(reg) = region {
                args["region"] = reg;
            }
            let res = call_cua_tool(&client, &opts, "cua_screenshot", args).await?;
            if let Some(path) = out_path {
                if let Some(b64) = res.get("image_base64").and_then(Value::as_str) {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(b64)?;
                    fs::write(&path, bytes)?;
                    if !opts.json_out {
                        println!("截图已保存至: {}", path);
                    }
                }
            }
            if opts.json_out {
                let mut slim = res.clone();
                if let Some(m) = slim.as_object_mut() {
                    m.remove("image_base64");
                }
                println!("{}", serde_json::to_string_pretty(&slim)?);
            } else {
                println!("{}", res["text"].as_str().unwrap_or(""));
            }
        }
        "mouse" => {
            let act_raw = sub
                .first()
                .context("请指定鼠标动作: move|click|double-click|right-click|drag|scroll")?
                .as_str();
            let action = match act_raw {
                "double-click" => "double_click",
                "right-click" => "right_click",
                "middle-click" => "middle_click",
                other => other,
            };
            let mut pos_nums: Vec<f64> = Vec::new();
            let mut end_x: Option<f64> = None;
            let mut end_y: Option<f64> = None;
            let mut delta: Option<i64> = None;
            let mut space = "screen".to_string();
            let mut smooth = true;

            let mut j = 1;
            while j < sub.len() {
                match sub[j].as_str() {
                    "--end-x" => end_x = Some(take_opt_val(sub, &mut j, "--end-x")?.parse()?),
                    "--end-y" => end_y = Some(take_opt_val(sub, &mut j, "--end-y")?.parse()?),
                    "--delta" => delta = Some(take_opt_val(sub, &mut j, "--delta")?.parse()?),
                    "--space" => space = take_opt_val(sub, &mut j, "--space")?,
                    "--instant" => smooth = false,
                    tok => {
                        if let Ok(v) = tok.parse::<f64>() {
                            pos_nums.push(v);
                        }
                    }
                }
                j += 1;
            }

            let mut args = json!({
                "action": action,
                "coord_space": space,
                "smooth": smooth,
            });
            if pos_nums.len() >= 2 {
                args["x"] = json!(pos_nums[0]);
                args["y"] = json!(pos_nums[1]);
            }
            if let (Some(ex), Some(ey)) = (end_x, end_y) {
                args["end_x"] = json!(ex);
                args["end_y"] = json!(ey);
            }
            if let Some(d) = delta {
                args["scroll_delta"] = json!(d);
            } else if action == "scroll" && pos_nums.len() == 1 {
                args["scroll_delta"] = json!(pos_nums[0] as i64);
            }

            let res = call_cua_tool(&client, &opts, "cua_mouse_action", args).await?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!("{}", res["text"].as_str().unwrap_or(""));
            }
        }
        "click-tag" => {
            let tag_id: u64 = sub.first().context("请提供 SoM 控件编号 tag_id")?.parse()?;
            let mut button = "left".to_string();
            let mut j = 1;
            while j < sub.len() {
                if sub[j] == "--button" && j + 1 < sub.len() {
                    button = sub[j + 1].clone();
                    j += 2;
                } else {
                    j += 1;
                }
            }
            let res = call_cua_tool(
                &client,
                &opts,
                "cua_click_element",
                json!({ "tag_id": tag_id, "button": button }),
            )
            .await?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!("{}", res["text"].as_str().unwrap_or(""));
            }
        }
        "type" => {
            if sub.is_empty() {
                bail!("用法: lingkong-cli type \"要输入的文本\"");
            }
            let text = sub.join(" ");
            let res = call_cua_tool(
                &client,
                &opts,
                "cua_keyboard_action",
                json!({ "action": "type", "text": text }),
            )
            .await?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!("{}", res["text"].as_str().unwrap_or(""));
            }
        }
        "hotkey" => {
            if sub.is_empty() {
                bail!("用法: lingkong-cli hotkey ctrl shift p");
            }
            let res = call_cua_tool(
                &client,
                &opts,
                "cua_keyboard_action",
                json!({ "action": "hotkey", "keys": sub }),
            )
            .await?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!("{}", res["text"].as_str().unwrap_or(""));
            }
        }
        "windows" => {
            let act = sub.first().map(|s| s.as_str()).unwrap_or("list");
            let query = sub.get(1).cloned().unwrap_or_default();
            let res = call_cua_tool(
                &client,
                &opts,
                "cua_window_manage",
                json!({ "action": act, "query": query }),
            )
            .await?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!("{}", res["text"].as_str().unwrap_or(""));
                if act == "list" {
                    if let Some(arr) = res.pointer("/data/windows").and_then(Value::as_array) {
                        for w in arr.iter().take(20) {
                            println!(
                                "  [PID {:>6}] {:<20} {}",
                                w["pid"].as_u64().unwrap_or(0),
                                w["process_name"].as_str().unwrap_or(""),
                                w["title"].as_str().unwrap_or("")
                            );
                        }
                    }
                }
            }
        }
        "session" => {
            let act = sub.first().map(|s| s.as_str()).unwrap_or("status");
            let mut text: Option<String> = None;
            let mut j = 1;
            while j < sub.len() {
                if sub[j] == "--text" && j + 1 < sub.len() {
                    text = Some(sub[j + 1].clone());
                    j += 2;
                } else {
                    j += 1;
                }
            }
            let mut args = json!({ "action": act });
            if let Some(t) = text {
                args["status_text"] = json!(t);
            }
            let res = call_cua_tool(&client, &opts, "cua_session_control", args).await?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!("{}", res["text"].as_str().unwrap_or(""));
            }
        }
        "privacy" => {
            let act = sub.first().map(|s| s.as_str()).unwrap_or("list");
            let args = match act {
                "on" => json!({ "action": "set_enabled", "enabled": true }),
                "off" => json!({ "action": "set_enabled", "enabled": false }),
                "add" | "remove" => {
                    json!({ "action": act, "pattern": sub.get(1).cloned().unwrap_or_default() })
                }
                _ => json!({ "action": "list" }),
            };
            let res = call_cua_tool(&client, &opts, "cua_privacy_shield", args).await?;
            if opts.json_out {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!("{}", res["text"].as_str().unwrap_or(""));
            }
        }
        other => bail!(
            "未知子命令: {}（运行 `lingkong-cli --help` 查看帮助）",
            other
        ),
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (GlobalOpts, DeviceRoster) {
        let id = "LK-123-456".to_string();
        let remote = RemoteDevice {
            id: id.clone(),
            name: "workstation".into(),
            url: "https://relay.invalid/relay/LK-123-456".into(),
            token: "test-only".into(),
            note: String::new(),
        };
        (
            GlobalOpts {
                code: None,
                pin: None,
                device: None,
                relay: None,
                json_out: false,
            },
            DeviceRoster {
                active_device_id: id,
                devices: vec![remote],
            },
        )
    }

    #[test]
    fn ssh_cli_rejects_device_overrides_and_extra_arguments() {
        let (mut opts, _) = sample();
        let status = ["status".to_string()];
        assert_eq!(
            ssh_args(&opts, &status).unwrap(),
            json!({"action":"status"})
        );
        let mut args = ["run", "memory", "--grant", "fixture"]
            .map(str::to_string)
            .to_vec();
        assert_eq!(
            ssh_args(&opts, &args).unwrap(),
            json!({"action":"run","task":"memory","grant":"fixture"})
        );
        assert!(ssh_args(&opts, &args[..2]).is_err());
        args.push("extra".into());
        assert!(ssh_args(&opts, &args).is_err());
        opts.device = Some("local".into());
        assert!(ssh_args(&opts, &status).is_err());
        opts.device = None;
        opts.relay = Some("https://example.invalid".into());
        assert!(ssh_args(&opts, &status).is_err());
    }

    #[test]
    fn cli_resolves_aliases_but_never_redirects_a_grant() {
        let (mut opts, mut roster) = sample();
        let original = roster.devices[0].clone();
        assert!(saved_target(&roster, Some("local")).unwrap().is_none());
        assert_eq!(
            saved_target(&roster, Some("workstation"))
                .unwrap()
                .unwrap()
                .id,
            original.id
        );
        check_view_target(&roster, &opts, &original).unwrap();
        roster.active_device_id = "local".into();
        assert!(check_view_target(&roster, &opts, &original).is_err());

        opts.code = Some("123456".into());
        check_view_target(&roster, &opts, &original).unwrap();
        let mut other = original.clone();
        other.url = "https://other.invalid/relay/LK-123-456".into();
        assert!(check_view_target(&roster, &opts, &other).is_err());
        roster.devices[0].token = "changed".into();
        assert!(check_view_target(&roster, &opts, &original).is_err());
        roster.devices.clear();
        assert!(check_view_target(&roster, &opts, &original).is_err());
    }

    #[test]
    fn cli_refuses_missing_or_denied_sessions_and_rejects_echoes() {
        let key = "example-grant";
        let valid = ViewGrant {
            ok: true,
            session: Some(key.into()),
            error: None,
        };
        assert_eq!(valid.approved().unwrap(), key);
        for session in [None, Some(" ".into())] {
            let grant = ViewGrant {
                ok: true,
                session,
                error: None,
            };
            assert!(grant.approved().is_err());
        }
        let paused = ViewGrant {
            ok: false,
            session: Some(key.into()),
            error: Some("AI 已暂停".into()),
        };
        let msg = paused.approved().unwrap_err().to_string();
        assert!(msg.contains("暂停") && !msg.contains(key));
        assert!(contains_session(&json!({"data":[{"text":key}]}), key));
        assert!(contains_session(&json!({"lingkong_session":"other"}), key));
        assert!(!contains_session(&json!({"text":"ok"}), key));
    }
}
