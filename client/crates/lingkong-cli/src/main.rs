use anyhow::{Context, Result, bail};
use base64::Engine;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LOCAL_DAEMON_BASE: &str = "http://127.0.0.1:19828";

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
        .context("请先在设备互联中设置中继地址，或使用 --relay <URL>")
}

fn load_roster() -> DeviceRoster {
    fs::read_to_string(app_data_dir().join("devices.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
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

async fn resolve_endpoint(client: &Client, opts: &GlobalOpts) -> Result<(String, String, String)> {
    // 1. Direct ephemeral connection via --code LK-XXX-XXX --pin <验证码>
    if let Some(raw_code) = opts.code.as_deref() {
        let code = normalize_code(raw_code);
        let pin = opts
            .pin
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .context("使用 --code 远控设备时必须同时提供 --pin <6位验证码>")?;
        let relay = resolve_relay_url(opts.relay.as_deref())?;
        let url = format!("{}/relay/{}", relay, code);
        return Ok((url, pin.trim().to_string(), code));
    }

    // 2. Named device or active device from roster
    let roster = load_roster();
    let target = opts.device.as_deref().unwrap_or(&roster.active_device_id);
    if target.eq_ignore_ascii_case("local") || target == "本机" {
        let tok = ensure_local_daemon(client).await?;
        return Ok((LOCAL_DAEMON_BASE.to_string(), tok, "local".into()));
    }

    let norm = normalize_code(target);
    if let Some(dev) = roster.devices.iter().find(|d| {
        d.id.eq_ignore_ascii_case(target)
            || d.id.eq_ignore_ascii_case(&norm)
            || d.name.eq_ignore_ascii_case(target)
    }) {
        return Ok((dev.url.clone(), dev.token.clone(), dev.name.clone()));
    }
    bail!(
        "未找到设备「{}」，请先使用 `lingkong-cli connect <识别码> <6位验证码>` 连接或切回 local",
        target
    )
}

async fn call_cua_tool(
    client: &Client,
    opts: &GlobalOpts,
    tool_name: &str,
    arguments: Value,
) -> Result<Value> {
    let (base, token, label) = resolve_endpoint(client, opts).await?;
    let resp = client
        .post(format!("{}/api/call", base))
        .bearer_auth(&token)
        .header("X-LingKong-Caller", local_caller_name())
        .json(&json!({ "name": tool_name, "arguments": arguments }))
        .send()
        .await
        .with_context(|| format!("请求目标设备 [{}] ({}) 失败", label, base))?;

    let status = resp.status();
    let val: Value = resp.json().await.context("解析返回 JSON 失败")?;
    if !status.is_success() {
        let msg = val
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("请求被拒绝");
        bail!("HTTP {} [{}]: {}", status.as_u16(), label, msg);
    }
    Ok(val)
}

fn print_help() {
    println!(
        r#"LingKong 灵控命令行工具 (v0.5.0)

用法:
  lingkong-cli [全局选项] <子命令> [参数...]

全局选项:
  --code <识别码>        直接通过公网中继控制指定识别码设备（支持六位数字）
  --pin <6位验证码>      配合 --code 使用的 6 位数字临时验证码（或长期密钥）
  --device <目标>        指定已保存的设备 ID/别名，或 local（本机）
  --relay <URL>          指定中继地址，省略时读取本机设置
  --json                 以纯 JSON 格式输出结果（便于脚本与 Agent 解析）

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
  demo                                    在本机触发一键光效演练

示例:
  lingkong-cli status
  lingkong-cli --code <识别码> --pin <验证码> screenshot --out remote.webp --overlay som
  lingkong-cli connect <识别码> <验证码> --name 公司台式机
  lingkong-cli mouse click 500 500 --space normalized_1000
  lingkong-cli type "你好，来自灵控 CLI"
"#
    );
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
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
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

    let client = Client::builder()
        .timeout(Duration::from_secs(45))
        .pool_max_idle_per_host(4)
        .tcp_nodelay(true)
        .no_proxy()
        .build()?;

    let cmd = rest[0].as_str();
    let sub = &rest[1..];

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
            let roster = load_roster();
            if opts.json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "local": info, "roster": roster }))?
                );
            } else {
                println!("LingKong 灵控 v0.5.0");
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

            let mut roster = load_roster();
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
            let roster = load_roster();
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
            let mut roster = load_roster();
            if target.eq_ignore_ascii_case("local") || target == "本机" {
                roster.active_device_id = "local".into();
                save_roster(&roster)?;
                println!("已切换控制目标为: local (本机)");
            } else {
                let norm = normalize_code(target);
                let found = roster
                    .devices
                    .iter()
                    .find(|d| {
                        d.id.eq_ignore_ascii_case(target)
                            || d.id.eq_ignore_ascii_case(&norm)
                            || d.name.eq_ignore_ascii_case(target)
                    })
                    .cloned()
                    .with_context(|| format!("未找到设备: {}", target))?;
                roster.active_device_id = found.id.clone();
                save_roster(&roster)?;
                println!("已切换控制目标为: {} ({})", found.name, found.id);
            }
        }
        "remove" => {
            let target = sub.first().context("请提供要移除的设备 ID 或别名")?;
            let mut roster = load_roster();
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
            let (base, token, label) = resolve_endpoint(&client, &opts).await?;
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
        "demo" => {
            let tok = ensure_local_daemon(&client).await?;
            let resp: Value = client
                .post(format!("{}/api/demo", LOCAL_DAEMON_BASE))
                .bearer_auth(&tok)
                .send()
                .await?
                .json()
                .await?;
            println!("{}", resp["message"].as_str().unwrap_or("演练已启动"));
        }
        other => bail!(
            "未知子命令: {}（运行 `lingkong-cli --help` 查看帮助）",
            other
        ),
    }

    Ok(())
}
