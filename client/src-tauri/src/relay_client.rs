use base64::Engine;
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use lingkong_core::config::DAEMON_PORT;
use lingkong_core::state::LingKongState;

const COMPRESS_MIN_BYTES: usize = 1024;

fn http_to_ws_url(http_base: &str, device_id: &str, device_name: &str) -> String {
    let trimmed = http_base.trim().trim_end_matches('/');
    let ws_base = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{}", rest)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{}", rest)
    } else {
        format!("ws://{}", trimmed)
    };
    let encoded_name = url_encode_simple(device_name);
    format!(
        "{}/ws/agent?device_id={}&name={}&proto=2",
        ws_base, device_id, encoded_name
    )
}

fn url_encode_simple(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Encode Binary Frame v2: [4-byte BE meta_len][UTF-8 JSON meta][raw or zlib-compressed body]
/// Completely eliminates double-Base64 (+33%) and applies fast zlib level-3 compression on text/JSON.
fn encode_binary_frame(mut meta: Value, raw_body: &[u8]) -> Vec<u8> {
    let (body_payload, compressed) = if raw_body.len() >= COMPRESS_MIN_BYTES {
        let mut enc = ZlibEncoder::new(Vec::with_capacity(raw_body.len() / 2), Compression::fast());
        if enc.write_all(raw_body).is_ok() {
            if let Ok(z) = enc.finish() {
                if z.len() + 64 < raw_body.len() {
                    (z, true)
                } else {
                    (raw_body.to_vec(), false)
                }
            } else {
                (raw_body.to_vec(), false)
            }
        } else {
            (raw_body.to_vec(), false)
        }
    } else {
        (raw_body.to_vec(), false)
    };

    if let Some(obj) = meta.as_object_mut() {
        obj.insert("compressed".into(), Value::Bool(compressed));
    }

    let meta_bytes = serde_json::to_vec(&meta).unwrap_or_else(|_| b"{}".to_vec());
    let meta_len = meta_bytes.len() as u32;

    let mut frame = Vec::with_capacity(4 + meta_bytes.len() + body_payload.len());
    frame.extend_from_slice(&meta_len.to_be_bytes());
    frame.extend_from_slice(&meta_bytes);
    frame.extend_from_slice(&body_payload);
    frame
}

/// Decode Binary Frame v2 into (meta_json, raw_body_bytes).
fn decode_binary_frame(data: &[u8]) -> Option<(Value, Vec<u8>)> {
    if data.len() < 4 {
        return None;
    }
    let meta_len = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    if data.len() < 4 + meta_len {
        return None;
    }
    let meta: Value = serde_json::from_slice(&data[4..4 + meta_len]).ok()?;
    let payload = &data[4 + meta_len..];
    let compressed = meta
        .get("compressed")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let body = if compressed && !payload.is_empty() {
        let mut dec = ZlibDecoder::new(payload);
        let mut out = Vec::with_capacity(payload.len() * 2);
        if dec.read_to_end(&mut out).is_ok() {
            out
        } else {
            return None;
        }
    } else {
        payload.to_vec()
    };

    Some((meta, body))
}

/// Spawns the outbound WebSocket reverse-tunnel worker to LingKong Cloud Relay.
/// Uses Binary Frame v2 + adaptive zlib compression for minimal bandwidth consumption.
pub fn spawn_relay_tunnel_worker(state: Arc<LingKongState>) {
    tauri::async_runtime::spawn(async move {
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(42))
            .pool_max_idle_per_host(4)
            .tcp_nodelay(true)
            .no_proxy()
            .build()
            .expect("Failed to create relay local HTTP client");

        loop {
            let (enabled, relay_url, device_id, device_name) = {
                let cfg = state.config.read();
                (
                    cfg.relay_enabled,
                    cfg.relay_url.clone(),
                    cfg.device_id.clone(),
                    cfg.device_name.clone(),
                )
            };

            if !enabled || relay_url.trim().is_empty() {
                state.set_relay_connected(false);
                tokio::time::sleep(Duration::from_millis(600)).await;
                continue;
            }

            let ws_url = http_to_ws_url(&relay_url, &device_id, &device_name);
            tracing::info!("Connecting to LingKong Cloud Relay: {}", ws_url);

            match tokio_tungstenite::connect_async(&ws_url).await {
                Ok((ws_stream, _)) => {
                    tracing::info!(
                        "Connected to LingKong Cloud Relay v2 (device_id={})",
                        device_id
                    );
                    state.set_relay_connected(true);

                    let (mut ws_write, mut ws_read) = ws_stream.split();
                    let (tx, mut rx) = mpsc::channel::<Message>(64);

                    let writer_handle = tokio::spawn(async move {
                        while let Some(msg) = rx.recv().await {
                            if ws_write.send(msg).await.is_err() {
                                break;
                            }
                        }
                    });

                    // Lightweight config watcher + 45s WS control-frame keepalive (~0.13 B/s idle)
                    let mut check_tick = tokio::time::interval(Duration::from_secs(3));
                    let mut tick_count: u32 = 0;

                    loop {
                        tokio::select! {
                            _ = check_tick.tick() => {
                                let (still_en, cur_url) = {
                                    let c = state.config.read();
                                    (c.relay_enabled, c.relay_url.clone())
                                };
                                if !still_en || cur_url != relay_url {
                                    tracing::info!("Relay config changed or disabled; closing tunnel");
                                    break;
                                }
                                tick_count += 1;
                                if tick_count % 15 == 0 {
                                    let _ = tx.send(Message::Ping(Vec::new().into())).await;
                                }
                            }
                            next_msg = ws_read.next() => {
                                match next_msg {
                                    Some(Ok(Message::Binary(bin))) => {
                                        if let Some((meta, body)) = decode_binary_frame(&bin) {
                                            if meta.get("type").and_then(Value::as_str) == Some("http_request") {
                                                let client_c = http_client.clone();
                                                let tx_c = tx.clone();
                                                tokio::spawn(async move {
                                                    let (resp_meta, resp_body) =
                                                        forward_to_local_daemon(&client_c, meta, body).await;
                                                    let frame = encode_binary_frame(resp_meta, &resp_body);
                                                    let _ = tx_c.send(Message::Binary(frame.into())).await;
                                                });
                                            }
                                        }
                                    }
                                    Some(Ok(Message::Text(txt))) => {
                                        // Backward-compatible v1 JSON text frame fallback
                                        if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                                            if val.get("type").and_then(Value::as_str) == Some("http_request") {
                                                let body_bytes = val
                                                    .get("body_b64")
                                                    .and_then(Value::as_str)
                                                    .filter(|s| !s.is_empty())
                                                    .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                                                    .unwrap_or_default();
                                                let client_c = http_client.clone();
                                                let tx_c = tx.clone();
                                                tokio::spawn(async move {
                                                    let (resp_meta, resp_body) =
                                                        forward_to_local_daemon(&client_c, val, body_bytes).await;
                                                    let frame = encode_binary_frame(resp_meta, &resp_body);
                                                    let _ = tx_c.send(Message::Binary(frame.into())).await;
                                                });
                                            }
                                        }
                                    }
                                    Some(Ok(Message::Ping(p))) => {
                                        let _ = tx.send(Message::Pong(p)).await;
                                    }
                                    Some(Ok(Message::Close(_))) | None => break,
                                    Some(Err(e)) => {
                                        tracing::warn!("Relay WS read error: {}", e);
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }

                    writer_handle.abort();
                    state.set_relay_connected(false);
                }
                Err(e) => {
                    tracing::warn!("Relay connect failed ({}): {}", ws_url, e);
                    state.set_relay_connected(false);
                }
            }

            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}

async fn forward_to_local_daemon(
    client: &reqwest::Client,
    req_meta: Value,
    body_bytes: Vec<u8>,
) -> (Value, Vec<u8>) {
    let req_id = req_meta
        .get("req_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let method_str = req_meta
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("POST");
    let path = req_meta
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("/mcp");

    let method =
        reqwest::Method::from_bytes(method_str.as_bytes()).unwrap_or(reqwest::Method::POST);
    let url = format!("http://127.0.0.1:{}{}", DAEMON_PORT, path);
    let mut builder = client
        .request(method, &url)
        .header("X-LingKong-Via-Relay", "1");

    if let Some(hdrs) = req_meta.get("headers").and_then(Value::as_object) {
        for (k, v) in hdrs {
            if let Some(vs) = v.as_str() {
                builder = builder.header(k.as_str(), vs);
            }
        }
    }
    if !body_bytes.is_empty() {
        builder = builder.body(body_bytes);
    }

    match builder.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/json")
                .to_string();
            let resp_bytes = resp.bytes().await.unwrap_or_default().to_vec();
            (
                json!({
                    "type": "http_response",
                    "req_id": req_id,
                    "status": status,
                    "content_type": content_type,
                }),
                resp_bytes,
            )
        }
        Err(e) => {
            let err_body = json!({
                "ok": false,
                "error": format!("本地灵控守护进程转发失败: {}", e)
            })
            .to_string()
            .into_bytes();
            (
                json!({
                    "type": "http_response",
                    "req_id": req_id,
                    "status": 502,
                    "content_type": "application/json",
                }),
                err_body,
            )
        }
    }
}
