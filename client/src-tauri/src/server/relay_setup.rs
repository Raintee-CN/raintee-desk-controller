//! First-run Desktop setup. No relay address is distributed with the client.
use super::ServerCtx;
use lingkong_core::config::{PersistedSettings, load_settings, save_settings, settings_path};
use lingkong_core::state::EngineConfig;
use reqwest::{Client, StatusCode, Url, redirect};
use serde::Deserialize;
use std::time::Duration;
use tauri::{Manager, WebviewWindow};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SetupRequest {
    Skip {},
    Connect {
        url: String,
        #[serde(default, rename = "allowHttp")]
        allow_http: bool,
    },
}

const INVALID: &str = "请填写完整的 HTTP 或 HTTPS 地址，去掉账号、密码、查询参数和片段。";
const UNREACHABLE: &str = "无法访问中继，请检查地址、端口、网络和证书。";
const WRONG_SERVICE: &str = "该地址未返回灵控中继的健康状态，请检查服务地址和 /health 路径。";
const CHANGED: &str = "中继设置已变更，请关闭引导并在「系统设置 → 中继与连接」中查看。";

fn relay_base(input: &str, allow_http: bool) -> Result<String, &'static str> {
    let input = input.trim();
    let (_, rest) = input.split_once("://").ok_or(INVALID)?;
    let authority = rest.split('/').next().unwrap_or_default();
    if input.len() > 2048
        || input.contains(['\\', '?', '#'])
        || input.chars().any(|c| c.is_whitespace() || c.is_control())
        || authority.is_empty()
        || authority.contains('@')
        || authority.ends_with(':')
    {
        return Err(INVALID);
    }
    let url = Url::parse(input).map_err(|_| INVALID)?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.has_host()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(INVALID);
    }
    if url.scheme() == "http" && !allow_http {
        return Err("HTTP 会明文传输数据，请改用 HTTPS 或确认风险。");
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

#[derive(Deserialize)]
struct Health {
    status: String,
    service: String,
}

async fn check_health(base: &str) -> Result<(), &'static str> {
    // Never forward local daemon headers, device identity or a PIN to a candidate.
    let mut response = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| UNREACHABLE)?
        .get(format!("{base}/health"))
        .send()
        .await
        .map_err(|_| UNREACHABLE)?;
    if response.status() != StatusCode::OK {
        return Err(WRONG_SERVICE);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNREACHABLE)? {
        if body.len() + chunk.len() > 16 * 1024 {
            return Err(WRONG_SERVICE);
        }
        body.extend_from_slice(&chunk);
    }
    let health: Health = serde_json::from_slice(&body).map_err(|_| WRONG_SERVICE)?;
    if health.service != "lingkong-relay" || health.status != "ok" {
        return Err(WRONG_SERVICE);
    }
    Ok(())
}

fn commit(
    current: &mut EngineConfig,
    url: Option<String>,
    save: impl FnOnce(&EngineConfig) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if current.relay_enabled || !current.relay_url.trim().is_empty() {
        return Err(CHANGED);
    }
    let mut next = current.clone();
    next.relay_setup_pending = false;
    if let Some(url) = url {
        next.relay_url = url;
        next.relay_enabled = true;
    }
    // Do not wake the tunnel worker with settings that could not be persisted.
    save(&next)?;
    *current = next;
    Ok(())
}

fn require_main(window: &WebviewWindow) -> Result<(), &'static str> {
    if window.label() != "main"
        || !window.is_visible().unwrap_or(false)
        || !window.is_focused().unwrap_or(false)
    {
        return Err("请在灵控主窗口中确认中继设置。");
    }
    Ok(())
}

#[tauri::command]
pub async fn relay_setup(
    window: WebviewWindow,
    app: tauri::AppHandle,
    request: SetupRequest,
) -> Result<(), String> {
    require_main(&window)?;
    let ctx = app.try_state::<ServerCtx>().ok_or("桌面端尚未就绪。")?;
    let url = match request {
        SetupRequest::Skip {} => None,
        SetupRequest::Connect { url, allow_http } => {
            let base = relay_base(&url, allow_http)?;
            check_health(&base).await?;
            require_main(&window)?;
            Some(base)
        }
    };
    // Only the short local commit excludes concurrent updates and control sessions.
    let _guard = ctx.begin_exclusive_change()?;
    let mut cfg = ctx.state.config.write();
    commit(&mut cfg, url, |next| {
        if !matches!(settings_path().try_exists(), Ok(false)) && load_settings().is_none() {
            return Err("无法读取原有配置，请检查配置文件后重试。");
        }
        save_settings(&PersistedSettings {
            config: next.clone(),
            privacy_rules: ctx.state.privacy_rules.read().clone(),
        })
        .map_err(|_| "保存失败，请检查本机配置目录的写入权限和可用空间。")
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn normalizes_base_and_requires_http_consent() {
        assert_eq!(
            relay_base(" HTTPS://Example.com:443/lk/// ", false).unwrap(),
            "https://example.com/lk"
        );
        assert_eq!(
            relay_base("http://[::1]:8090/", true).unwrap(),
            "http://[::1]:8090"
        );
        assert!(relay_base("http://example.com", false).is_err());
        for bad in [
            "",
            "relay.example",
            "file:///etc",
            "https:///path",
            "http:example.com",
            "ws://example.com",
            "https://user:pass@host",
            "https://@host",
            "http://host:0",
            "https://host?token=bad",
            "https://host/#hash",
            "https://ex ample.com",
            "https://host\\path",
            "https://host:99999",
            "https://host:",
        ] {
            assert!(relay_base(bad, true).is_err(), "{bad}");
        }
    }

    #[test]
    fn skip_persists_then_manual_setup_preserves_identity_and_access() {
        let mut cfg = EngineConfig::default();
        let original = cfg.clone();
        commit(&mut cfg, None, |next| {
            assert!(!next.needs_relay_setup() && !next.relay_enabled && next.relay_url.is_empty());
            Ok(())
        })
        .unwrap();
        cfg = serde_json::from_value(serde_json::to_value(&cfg).unwrap()).unwrap();
        assert!(!cfg.needs_relay_setup());
        let base = "https://example.com";
        commit(&mut cfg, Some(base.into()), |_| Ok(())).unwrap();
        assert!(cfg.relay_enabled && !cfg.needs_relay_setup());
        assert_eq!(cfg.relay_url, base);
        assert!(cfg.device_id == original.device_id && cfg.remote_token == original.remote_token);
        assert!(!cfg.remote_access_enabled);
        assert_eq!(commit(&mut cfg, None, |_| panic!()), Err(CHANGED));
        cfg.relay_enabled = false;
        assert_eq!(
            commit(&mut cfg, Some("https://other.example".into()), |_| panic!()),
            Err(CHANGED)
        );
    }

    #[test]
    fn write_failure_never_enables_relay_or_dismisses_setup() {
        let mut cfg = EngineConfig::default();
        for choice in [None, Some("https://example.com".to_owned())] {
            assert!(commit(&mut cfg, choice, |_| Err("failed")).is_err());
            assert!(cfg.needs_relay_setup());
        }
    }

    async fn probe(status: &str, body: &str) -> Result<(), &'static str> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/lk", listener.local_addr().unwrap());
        let reply = format!(
            "HTTP/1.1 {status}\r\nLocation: /other\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0; 4096];
            let mut len = 0;
            while !buf[..len].ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut buf[len..]).await.unwrap();
                assert!(n > 0);
                len += n;
            }
            let request = String::from_utf8_lossy(&buf[..len]).to_lowercase();
            assert!(request.starts_with("get /lk/health http/1.1\r\n"));
            assert!(!request.contains("authorization:") && !request.contains("cookie:"));
            stream.write_all(reply.as_bytes()).await.unwrap();
        });
        let result = check_health(&base).await;
        server.await.unwrap();
        result
    }

    // The companion test starts the Rust relay on loopback with a disposable profile.
    #[tokio::test]
    #[ignore = "run release/test-relay-setup.py --with-relay"]
    async fn first_run_and_restart_register_on_local_relay() {
        use lingkong_core::state::LingKongState;
        use std::sync::Arc;

        let root = std::path::PathBuf::from(std::env::var_os("LINGKONG_TEST_PROFILE").unwrap());
        assert_eq!(std::env::var_os("LOCALAPPDATA").unwrap(), root.as_os_str());
        assert!(root.is_absolute() && root.join("relay-fixture").is_file());
        assert!(!settings_path().try_exists().unwrap());
        let port: u16 = std::env::var("LINGKONG_TEST_RELAY_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let base = relay_base(&format!("http://127.0.0.1:{port}"), true).unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let make_state = || Arc::new(LingKongState::new(root.join("flights")));
        let state = make_state();
        assert!(state.config.read().needs_relay_setup());
        let original_id = state.config.read().device_id.clone();
        crate::relay_client::spawn_relay_tunnel_worker(state.clone());
        check_health(&base).await.unwrap();
        commit(&mut state.config.write(), Some(base.clone()), |cfg| {
            save_settings(&PersistedSettings {
                config: cfg.clone(),
                privacy_rules: state.privacy_rules.read().clone(),
            })
            .map_err(|_| "failed to write fixture")
        })
        .unwrap();

        async fn wait_for(state: &LingKongState, client: &Client, base: &str, online: bool) {
            tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    let info: serde_json::Value = client
                        .get(format!("{base}/health"))
                        .send()
                        .await
                        .unwrap()
                        .json()
                        .await
                        .unwrap();
                    if state.is_relay_connected() == online
                        && info["online_devices"] == u8::from(online)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .unwrap();
        }
        wait_for(&state, &client, &base, true).await;
        // A settings edit must preserve the relay, device ID and privacy rules.
        let rules = state.privacy_rules.read().len();
        state
            .update_config(|cfg| {
                cfg.hud_full = true;
                cfg.hud_keys = true;
                cfg.exclude_hud_from_capture = false;
            })
            .unwrap();
        // Quiesce this worker in memory only, then reload the on-disk config.
        state.config.write().relay_enabled = false;
        wait_for(&state, &client, &base, false).await;
        let restored = make_state();
        assert!(!restored.config.read().needs_relay_setup());
        assert!(restored.config.read().device_id == original_id);
        assert!(!restored.config.read().remote_access_enabled);
        let snap = restored.snapshot();
        assert!(snap.hud_full && snap.hud_keys && !snap.exclude_hud_from_capture);
        assert_eq!(restored.privacy_rules.read().len(), rules);
        crate::relay_client::spawn_relay_tunnel_worker(restored.clone());
        wait_for(&restored, &client, &base, true).await;
        // This file and its parent are owned by the disposable test profile.
        std::fs::write(settings_path(), b"invalid").unwrap();
        assert!(restored.update_config(|cfg| cfg.hud_full = false).is_err());
        assert!(restored.snapshot().hud_full);
        assert_eq!(std::fs::read(settings_path()).unwrap(), b"invalid");
    }

    #[tokio::test]
    async fn only_accepts_a_healthy_relay_without_redirects() {
        let ok = r#"{"service":"lingkong-relay","status":"ok","online_devices":2}"#;
        probe("200 OK", ok).await.unwrap();
        for bad in [
            "<html/>",
            r#"{"service":"other","status":"ok"}"#,
            r#"{"service":"lingkong-relay","status":"down"}"#,
            &" ".repeat(16385),
        ] {
            assert_eq!(probe("200 OK", bad).await, Err(WRONG_SERVICE));
        }
        assert_eq!(probe("302 Found", ok).await, Err(WRONG_SERVICE));
        assert_eq!(probe("503 Unavailable", ok).await, Err(WRONG_SERVICE));
    }
}
