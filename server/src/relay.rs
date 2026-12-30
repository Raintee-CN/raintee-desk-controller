use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        ConnectInfo, DefaultBodyLimit, OriginalUri, Path, Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use flate2::{Compression, write::GzEncoder};
use futures_util::{SinkExt, StreamExt};
use lingkong_protocol::{
    COMPRESS_MIN_BYTES, MAX_MESSAGE, decode_binary_frame, encode_binary_frame,
};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Write,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(45);
const HEARTBEAT: Duration = Duration::from_secs(45);
const QUEUE: usize = 64;
type Reply = (Value, Vec<u8>);

#[derive(Clone, Default)]
pub struct Relay(Arc<Inner>);
#[derive(Default)]
struct Inner {
    streams: crate::streams::Streams,
    agents: Mutex<HashMap<String, Arc<Agent>>>,
    requests: AtomicU64,
    replies: AtomicU64,
    timeouts: AtomicU64,
    rx_bytes: AtomicU64,
    tx_bytes: AtomicU64,
}

struct Agent {
    binary: bool,
    outgoing: mpsc::Sender<Message>,
    stop: watch::Sender<bool>,
    pending: Mutex<HashMap<String, oneshot::Sender<Reply>>>,
}

impl Agent {
    fn disconnect(&self) {
        self.stop.send_replace(true);
        self.pending.lock().clear();
    }
}

// Drop the slot even on client cancellation, timeout, or a failed write.
struct Pending {
    agent: Arc<Agent>,
    id: String,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.agent.pending.lock().remove(&self.id);
    }
}

impl Relay {
    fn register(&self, id: &str, agent: Arc<Agent>) -> (bool, usize) {
        let mut agents = self.0.agents.lock();
        let previous = agents.insert(id.to_owned(), agent);
        let online = agents.len();
        drop(agents);
        let replaced = if let Some(old) = previous {
            old.disconnect();
            true
        } else {
            false
        };
        (replaced, online)
    }

    fn remove(&self, id: &str, agent: &Arc<Agent>) -> usize {
        let mut agents = self.0.agents.lock();
        // An old reader may finish after the replacement is already online.
        if agents.get(id).is_some_and(|a| Arc::ptr_eq(a, agent)) {
            agents.remove(id);
        }
        let online = agents.len();
        drop(agents);
        agent.disconnect();
        online
    }

    pub fn summary(&self) -> (usize, u64, u64, u64) {
        (
            self.0.agents.lock().len(),
            self.0.requests.load(Relaxed),
            self.0.replies.load(Relaxed),
            self.0.timeouts.load(Relaxed),
        )
    }

    pub fn shutdown(&self) {
        for (_, agent) in self.0.agents.lock().drain() {
            agent.disconnect();
        }
    }
}

impl Relay {
    pub(crate) fn streams(&self) -> &crate::streams::Streams {
        &self.0.streams
    }
    pub(crate) fn online(&self, id: &str) -> bool {
        self.0.agents.lock().contains_key(id)
    }
}

pub fn app(relay: Relay) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ws/v3/{role}/{lane}", get(crate::streams::upgrade))
        .route("/ws/agent", get(upgrade))
        .route("/relay/{device_id}", any(proxy))
        .route("/relay/{device_id}/", any(proxy))
        .route("/relay/{device_id}/{*tail}", any(proxy))
        .layer(DefaultBodyLimit::max(MAX_MESSAGE))
        .with_state(relay)
}

async fn health(State(Relay(s)): State<Relay>) -> Json<Value> {
    Json(json!({
        "status":"ok", "service":"lingkong-relay","version":env!("CARGO_PKG_VERSION"),
        "protocol":"binary-v2+zlib","protocols":[1,2,3],"streams":s.streams.counts(), "online_devices":s.agents.lock().len(),
        "stats":{"requests":s.requests.load(Relaxed),"replies":s.replies.load(Relaxed),
        "timeouts":s.timeouts.load(Relaxed),"request_bytes":s.rx_bytes.load(Relaxed),
        "response_bytes":s.tx_bytes.load(Relaxed)}
    }))
}

#[derive(Deserialize)]
struct Register {
    device_id: String,
    #[serde(default)]
    proto: Option<u32>,
}

async fn upgrade(
    State(relay): State<Relay>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(q): Query<Register>,
    ws: WebSocketUpgrade,
) -> Response {
    let id = q.device_id.trim().to_owned();
    if id.is_empty() || id.chars().count() > 64 {
        crate::log_warn!(
            "agent_reject",
            "peer={} reason=invalid_device_id",
            peer.ip()
        );
        return (StatusCode::BAD_REQUEST, "Missing or invalid device_id").into_response();
    }
    let proto = q.proto.unwrap_or(1);
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| session(relay, id, peer, proto >= 2, socket))
}

async fn session(relay: Relay, id: String, peer: SocketAddr, binary: bool, socket: WebSocket) {
    let started = Instant::now();
    let (outgoing, mut queue) = mpsc::channel(QUEUE);
    let (stop, mut stopped) = watch::channel(false);
    let agent = Arc::new(Agent {
        binary,
        outgoing,
        stop,
        pending: Mutex::default(),
    });
    let (replaced, online) = relay.register(&id, agent.clone());
    let safe_id = crate::log::sanitize(&id);
    crate::log_info!(
        "agent_online",
        "device={} peer={} proto={} replaced={} online={}",
        safe_id,
        peer.ip(),
        if binary { "v2" } else { "v1" },
        replaced,
        online
    );
    let (mut sink, mut stream) = socket.split();

    let writer = async {
        let mut beat = tokio::time::interval(HEARTBEAT);
        beat.tick().await;
        loop {
            let msg = tokio::select! {
                _=beat.tick()=>Message::Ping(Bytes::new()),
                msg=queue.recv()=>match msg {Some(m)=>m,None=>break},
            };
            if sink.send(msg).await.is_err() {
                break;
            }
        }
    };
    let reader = async {
        while let Ok(Some(Ok(msg))) = tokio::time::timeout(HEARTBEAT * 2, stream.next()).await {
            let response = match msg {
                Message::Close(_) => break,
                // tungstenite automatically replies to control pings.
                Message::Ping(_) | Message::Pong(_) => continue,
                Message::Binary(buf) => {
                    tokio::task::spawn_blocking(move || decode_binary_frame(&buf))
                        .await
                        .ok()
                        .flatten()
                }
                Message::Text(text) => {
                    let Ok(meta) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    if meta["type"] == "ping" {
                        let ts = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs_f64();
                        let pong = json!({"type":"pong","ts":ts});
                        if agent
                            .outgoing
                            .try_send(Message::Text(pong.to_string().into()))
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    BASE64
                        .decode(meta["body_b64"].as_str().unwrap_or(""))
                        .ok()
                        .map(|body| (meta, body))
                }
            };
            if let Some((meta, body)) = response
                && meta["type"] == "http_response"
                && let Some(id) = meta["req_id"].as_str()
                && let Some(tx) = agent.pending.lock().remove(id)
            {
                let _ = tx.send((meta, body));
            }
        }
    };
    let reason = tokio::select! {
        _=stopped.changed()=>"replaced_or_shutdown",
        _=reader=>"closed_or_timeout",
        _=writer=>"write_failed",
    };
    let online = relay.remove(&id, &agent);
    crate::log_info!(
        "agent_offline",
        "device={} peer={} reason={} duration_s={} online={}",
        safe_id,
        peer.ip(),
        reason,
        started.elapsed().as_secs(),
        online
    );
}

fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"ok":false,"error":msg}))).into_response()
}

fn pack(binary: bool, mut meta: Value, body: Bytes) -> Message {
    if binary {
        Message::Binary(encode_binary_frame(meta, &body).into())
    } else {
        meta["body_b64"] = json!(BASE64.encode(body));
        Message::Text(meta.to_string().into())
    }
}

fn gzip_accepted(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',').any(|entry| {
                let mut parts = entry.split(';');
                parts
                    .next()
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("gzip"))
                    && !parts.any(|p| {
                        p.trim()
                            .strip_prefix("q=")
                            .and_then(|v| v.parse::<f32>().ok())
                            == Some(0.0)
                    })
            })
        })
}

fn compress(body: Vec<u8>) -> (Vec<u8>, bool) {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::new(3));
    if let Ok(z) = encoder.write_all(&body).and_then(|_| encoder.finish())
        && z.len() + 64 < body.len()
    {
        return (z, true);
    }
    (body, false)
}

async fn proxy(
    State(Relay(s)): State<Relay>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(params): Path<HashMap<String, String>>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let started = Instant::now();
    let device_id = params["device_id"].trim();
    let safe_dev = crate::log::sanitize(device_id);
    let tail = uri
        .path()
        .splitn(4, '/')
        .nth(3)
        .unwrap_or("")
        .trim_start_matches('/');
    let safe_path = crate::log::sanitize(&format!("/{tail}"));
    let req_bytes = body.len();

    let Some(agent) = s.agents.lock().get(device_id).cloned() else {
        crate::log_warn!(
            "relay_http",
            "device={} peer={} method={} path={} status=503 ms={} reason=device_offline",
            safe_dev,
            peer.ip(),
            method.as_str(),
            safe_path,
            started.elapsed().as_millis()
        );
        return error(StatusCode::SERVICE_UNAVAILABLE, "目标设备当前未连接到中继");
    };
    let mut path = format!("/{tail}");
    if let Some(query) = uri.query() {
        path.push('?');
        path.push_str(query);
    }
    let mut forwarded = json!({"X-LingKong-Caller": format!("Relay/{}",peer.ip())});
    for name in ["Authorization", "Content-Type", "X-LingKong-Caller"] {
        if let Some(value) = headers.get(name).and_then(|h| h.to_str().ok()) {
            forwarded[name] = Value::String(value.to_owned());
        }
    }

    let id = Uuid::new_v4().simple().to_string();
    let (tx, rx) = oneshot::channel();
    {
        let mut calls = agent.pending.lock();
        if *agent.stop.borrow() {
            crate::log_warn!(
                "relay_http",
                "device={} peer={} method={} path={} status=502 ms={} reason=tunnel_closed",
                safe_dev,
                peer.ip(),
                method.as_str(),
                safe_path,
                started.elapsed().as_millis()
            );
            return error(StatusCode::BAD_GATEWAY, "中继隧道已断开");
        }
        if calls.len() >= QUEUE {
            crate::log_warn!(
                "relay_http",
                "device={} peer={} method={} path={} status=503 ms={} reason=queue_full",
                safe_dev,
                peer.ip(),
                method.as_str(),
                safe_path,
                started.elapsed().as_millis()
            );
            return error(StatusCode::SERVICE_UNAVAILABLE, "目标设备繁忙");
        }
        calls.insert(id.clone(), tx);
    }
    let _pending = Pending {
        agent: agent.clone(),
        id: id.clone(),
    };
    let meta = json!({"type":"http_request","req_id":id,"method":method.as_str(),"path":path,"headers":forwarded});
    s.requests.fetch_add(1, Relaxed);
    s.rx_bytes.fetch_add(req_bytes as u64, Relaxed);
    let binary = agent.binary;
    let exchange = async {
        let frame = if body.len() >= COMPRESS_MIN_BYTES {
            tokio::task::spawn_blocking(move || pack(binary, meta, body))
                .await
                .ok()?
        } else {
            pack(binary, meta, body)
        };
        agent.outgoing.send(frame).await.ok()?;
        rx.await.ok()
    };
    let (reply, data) = match tokio::time::timeout(WAIT, exchange).await {
        Ok(Some(pair)) => pair,
        Ok(None) => {
            crate::log_warn!(
                "relay_http",
                "device={} peer={} method={} path={} status=502 ms={} reason=tunnel_broken",
                safe_dev,
                peer.ip(),
                method.as_str(),
                safe_path,
                started.elapsed().as_millis()
            );
            return error(StatusCode::BAD_GATEWAY, "中继隧道中断");
        }
        Err(_) => {
            s.timeouts.fetch_add(1, Relaxed);
            crate::log_warn!(
                "relay_http",
                "device={} peer={} method={} path={} status=504 ms={} reason=timeout",
                safe_dev,
                peer.ip(),
                method.as_str(),
                safe_path,
                started.elapsed().as_millis()
            );
            return error(StatusCode::GATEWAY_TIMEOUT, "中继转发超时，目标设备无响应");
        }
    };
    s.replies.fetch_add(1, Relaxed);
    let resp_bytes = data.len();
    s.tx_bytes.fetch_add(resp_bytes as u64, Relaxed);
    let status = reply["status"].as_u64().unwrap_or(200);
    let Some(status) = u16::try_from(status)
        .ok()
        .and_then(|n| StatusCode::from_u16(n).ok())
    else {
        return error(StatusCode::BAD_GATEWAY, "目标设备响应无效");
    };
    let mime = reply["content_type"]
        .as_str()
        .and_then(|s| HeaderValue::from_str(s).ok())
        .unwrap_or(HeaderValue::from_static("application/json"));
    let may_compress = data.len() >= COMPRESS_MIN_BYTES;
    let (bytes, compressed) = if may_compress && gzip_accepted(&headers) {
        let Ok(result) = tokio::task::spawn_blocking(move || compress(data)).await else {
            return error(StatusCode::BAD_GATEWAY, "响应压缩失败");
        };
        result
    } else {
        (data, false)
    };
    crate::log_info!(
        "relay_http",
        "device={} peer={} method={} path={} status={} ms={} req_bytes={} resp_bytes={} gzip={}",
        safe_dev,
        peer.ip(),
        method.as_str(),
        safe_path,
        status.as_u16(),
        started.elapsed().as_millis(),
        req_bytes,
        resp_bytes,
        compressed
    );
    let mut result = (status, bytes).into_response();
    let out = result.headers_mut();
    out.insert(header::CONTENT_TYPE, mime);
    if may_compress {
        out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    if compressed {
        out.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Arc<Agent> {
        let (outgoing, _) = mpsc::channel(1);
        Arc::new(Agent {
            binary: true,
            outgoing,
            stop: watch::channel(false).0,
            pending: Mutex::default(),
        })
    }

    #[test]
    fn replacement_cancels_only_the_old_agent() {
        let relay = Relay::default();
        let first = fixture();
        let second = fixture();
        relay.register("desktop", first.clone());
        let (tx, mut rx) = oneshot::channel();
        first.pending.lock().insert("request".into(), tx);
        relay.register("desktop", second.clone());
        relay.remove("desktop", &first);
        assert!(matches!(
            rx.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(Arc::ptr_eq(&relay.0.agents.lock()["desktop"], &second));
        assert!(!*second.stop.borrow());
        relay.shutdown();
        assert!(*second.stop.borrow());
        assert!(relay.0.agents.lock().is_empty());
    }

    #[test]
    fn cancelled_request_releases_its_slot() {
        let agent = fixture();
        let id = "aborted".to_owned();
        let (tx, _rx) = oneshot::channel();
        agent.pending.lock().insert(id.clone(), tx);
        drop(Pending {
            agent: agent.clone(),
            id,
        });
        assert!(agent.pending.lock().is_empty());
    }

    #[test]
    fn gzip_is_negotiated_and_must_save_space() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip;q=0, br"),
        );
        assert!(!gzip_accepted(&headers));
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("br, GZIP"),
        );
        assert!(gzip_accepted(&headers));
        assert!(!compress(vec![0; 50]).1);
        assert!(compress(vec![0; 4096]).1);
    }
}
