//! A v2 share is the rendezvous. No v3 socket can create or approve a share.
//! Each approved session has independent video, manual input and MCP lanes.
#[cfg(test)]
mod tests;

use super::{
    CallerContext, ServerCtx,
    share::{self, Phase},
    sharing_api::{self, Request},
};
use axum::{
    Json,
    extract::{
        ConnectInfo, Path, State, WebSocketUpgrade,
        ws::{Message as ServerMessage, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use futures_util::{SinkExt, StreamExt};
use lingkong_core::config::{DAEMON_PORT, detect_lan_ipv4};
use lingkong_protocol::v3::{self, LANES};
use parking_lot::Mutex;
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::TcpStream,
    sync::Mutex as AsyncMutex,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, &'static str>;
const BROKEN: &str = "实时通道已断开";
const CHANGED: &str = "观屏会话已变更";
const SETUP: Duration = Duration::from_millis(1250);

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Offer {
    key: Uuid,
    pipe: Uuid,
    device: String,
    cloud: bool,
    lan: Option<Ipv4Addr>,
}
impl Offer {
    fn proof(&self, label: &str, nonce: Uuid) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA256, self.key.as_bytes());
        B64.encode(
            hmac::sign(
                &key,
                format!("LK3/{}/{label}/{nonce}", self.pipe).as_bytes(),
            )
            .as_ref(),
        )
    }
    fn address(&self) -> Result<String> {
        let ip = self
            .lan
            .filter(|a| a.is_private())
            .ok_or("被控端没有可用的局域网地址")?;
        Ok(format!("{ip}:{DAEMON_PORT}"))
    }
}

fn current(ctx: &ServerCtx, id: Uuid, offer: &Offer) -> bool {
    let cfg = ctx.state.config.read();
    let enabled = if offer.cloud {
        cfg.relay_enabled
    } else {
        cfg.remote_access_enabled
    };
    drop(cfg);
    enabled
        && ctx.host.session.lock().as_ref().is_some_and(|s| {
            s.id == id
                && s.phase != Phase::Pending
                && !s.expired(Instant::now())
                && s.pipe.as_ref().is_some_and(|p| p.pipe == offer.pipe)
        })
}

pub(super) fn offer(ctx: &ServerCtx, caller: &CallerContext, id: Uuid) -> Result<Value> {
    let (base, device) = {
        let cfg = ctx.state.config.read();
        (cfg.relay_url.clone(), cfg.device_id.clone())
    };
    let lan = detect_lan_ipv4()
        .parse::<Ipv4Addr>()
        .ok()
        .filter(Ipv4Addr::is_private);
    let o = Offer {
        key: Uuid::new_v4(),
        pipe: Uuid::new_v4(),
        device,
        cloud: caller.via_relay,
        lan,
    };
    {
        let mut slot = ctx.host.session.lock();
        let s = share::require_session(&mut slot, id)?;
        if s.phase == Phase::Pending || s.frames.is_empty() {
            return Err("请先同意共享并接收首帧");
        }
        s.pipe = Some(o.clone());
    }
    if o.cloud {
        for lane in LANES {
            let (cx, who, desc, base) = (ctx.clone(), caller.clone(), o.clone(), base.clone());
            tokio::spawn(async move {
                if let Ok(Ok(ws)) = timeout(SETUP, cloud(&base, "agent", lane, &desc)).await {
                    let _ = serve(cx, who, id, desc, lane, ws).await;
                }
            });
        }
    }
    Ok(json!({"ok":true,"offer":o}))
}

// An availability check covers only the private address provided by the approved peer.
// A different machine with the same LAN address cannot prove possession of the offer.
fn direct_request(
    ctx: &ServerCtx,
    peer: SocketAddr,
    h: &HeaderMap,
    lane: &str,
) -> Option<(Uuid, Offer, CallerContext, Uuid)> {
    if !matches!(peer.ip(),std::net::IpAddr::V4(a) if a.is_private())
        || h.contains_key("origin")
        || h.contains_key("x-lingkong-via-relay")
    {
        return None;
    }
    let nonce = Uuid::parse_str(h.get("x-lk-nonce")?.to_str().ok()?).ok()?;
    let (id, o, label) = {
        let slot = ctx.host.session.lock();
        let s = slot.as_ref()?;
        (s.id, s.pipe.clone()?, s.caller.clone())
    };
    if !current(ctx, id, &o) || o.proof(lane, nonce) != h.get("x-lk-proof")?.to_str().ok()? {
        return None;
    }
    let who = CallerContext {
        is_remote: true,
        caller_label: label,
        via_relay: o.cloud,
    };
    Some((id, o, who, nonce))
}
pub(super) async fn probe(
    State(ctx): State<ServerCtx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    match direct_request(&ctx, peer, &headers, "probe") {
        Some((_, o, _, nonce)) => Json(json!({"proof":o.proof("peer",nonce)})).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
pub(super) async fn direct(
    State(ctx): State<ServerCtx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(name): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(lane) = LANES.into_iter().find(|v| *v == name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some((id, o, who, _)) = direct_request(&ctx, peer, &headers, lane) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    ws.max_message_size(2 << 20)
        .on_upgrade(move |socket| async move {
            let _ = serve(ctx, who, id, o, lane, Wire::Direct(Box::new(socket))).await;
        })
}

enum Wire {
    Out(Box<WebSocketStream<MaybeTlsStream<TcpStream>>>),
    Direct(Box<WebSocket>),
}
impl Wire {
    async fn send(&mut self, data: Vec<u8>) -> Result<()> {
        match self {
            Self::Out(ws) => ws
                .send(Message::Binary(data.into()))
                .await
                .map_err(|_| BROKEN),
            Self::Direct(ws) => ws
                .send(ServerMessage::Binary(data.into()))
                .await
                .map_err(|_| BROKEN),
        }
    }
    async fn recv(&mut self) -> Result<axum::body::Bytes> {
        loop {
            match self {
                Self::Out(ws) => match ws.next().await {
                    Some(Ok(Message::Binary(d))) => return Ok(d),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => return Err(BROKEN),
                },
                Self::Direct(ws) => match ws.next().await {
                    Some(Ok(ServerMessage::Binary(d))) => return Ok(d),
                    Some(Ok(ServerMessage::Ping(_) | ServerMessage::Pong(_))) => continue,
                    _ => return Err(BROKEN),
                },
            }
        }
    }
    async fn write_json(&mut self, v: &impl Serialize) -> Result<()> {
        self.send(serde_json::to_vec(v).map_err(|_| BROKEN)?).await
    }
    async fn read_json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T> {
        serde_json::from_slice(&self.recv().await?).map_err(|_| BROKEN)
    }
}
async fn cloud(base: &str, role: &str, lane: &str, o: &Offer) -> Result<Wire> {
    let url = base.trim_end_matches('/');
    let ws = if let Some(rest) = url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else {
        format!("ws://{}", url.strip_prefix("http://").ok_or(BROKEN)?)
    };
    let mut req = format!("{ws}/ws/v3/{role}/{lane}")
        .into_client_request()
        .map_err(|_| BROKEN)?;
    req.headers_mut()
        .insert("x-lingkong-device", o.device.parse().map_err(|_| BROKEN)?);
    req.headers_mut().insert(
        "x-lingkong-pipe",
        o.pipe.to_string().parse().map_err(|_| BROKEN)?,
    );
    let (ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|_| BROKEN)?;
    Ok(Wire::Out(Box::new(ws)))
}

async fn open(base: Option<&str>, lane: &str, o: &Offer) -> Result<Wire> {
    let nonce = Uuid::new_v4();
    let mut w = if let Some(base) = base {
        cloud(base, "viewer", lane, o).await?
    } else {
        let mut req = format!("ws://{}/api/v3/ws/{lane}", o.address()?)
            .into_client_request()
            .map_err(|_| BROKEN)?;
        req.headers_mut()
            .insert("x-lk-nonce", nonce.to_string().parse().map_err(|_| BROKEN)?);
        req.headers_mut().insert(
            "x-lk-proof",
            o.proof(lane, nonce).parse().map_err(|_| BROKEN)?,
        );
        let (ws, _) = tokio_tungstenite::connect_async(req)
            .await
            .map_err(|_| BROKEN)?;
        Wire::Out(Box::new(ws))
    };
    w.write_json(&json!({"nonce":nonce,"auth":o.proof(&format!("viewer-{lane}"),nonce)}))
        .await?;
    let reply: Value = w.read_json().await?;
    if reply["ready"] != o.proof(&format!("host-{lane}"), nonce) {
        return Err(BROKEN);
    }
    Ok(w)
}

#[derive(Deserialize, Serialize, Clone)]
struct Viewport {
    monitor: usize,
    width: u32,
}

// The viewer grants at most two unconsumed frames. Backpressure stops capture
// and the host lease expires if the window disappears, even with a live TCP connection.
async fn video(ctx: &ServerCtx, id: Uuid, o: &Offer, w: &mut Wire) -> Result<()> {
    let mut target: Viewport = w.read_json().await?;
    let mut credit = 2;
    let mut next = Instant::now();
    loop {
        if credit == 0 {
            target = w.read_json().await?;
            credit = 1;
        }
        tokio::time::sleep_until(next.into()).await;
        if !current(ctx, id, o) {
            return Err(CHANGED);
        }
        let req = Request {
            id,
            action: "frame".into(),
            monitor: target.monitor,
            width: target.width,
            frame: 0,
            sequence: 0,
            revision: 0,
            input: None,
            proof: None,
        };
        let start = Instant::now();
        let (mut meta, image) = sharing_api::frame(ctx, &req).await?;
        if !current(ctx, id, o) {
            return Err(CHANGED);
        }
        meta["encodeMs"] = json!(start.elapsed().as_millis());
        next = start + Duration::from_millis(if meta["phase"] == "manual" { 33 } else { 50 });
        w.send(v3::pack(&meta, &image).ok_or(BROKEN)?).await?;
        credit -= 1;
    }
}

async fn serve(
    ctx: ServerCtx,
    who: CallerContext,
    id: Uuid,
    o: Offer,
    lane: &str,
    mut w: Wire,
) -> Result<()> {
    let hello: Value = timeout(Duration::from_secs(5), w.read_json())
        .await
        .map_err(|_| BROKEN)??;
    let nonce = Uuid::parse_str(hello["nonce"].as_str().ok_or(BROKEN)?).map_err(|_| BROKEN)?;
    if hello["auth"] != o.proof(&format!("viewer-{lane}"), nonce) || !current(&ctx, id, &o) {
        return Err(CHANGED);
    }
    w.write_json(&json!({"ready":o.proof(&format!("host-{lane}"),nonce)}))
        .await?;
    let closed = async {
        loop {
            sleep(Duration::from_millis(500)).await;
            if !current(&ctx, id, &o) {
                return Err(CHANGED);
            }
        }
    };
    let work = async {
        if lane == "video" {
            return video(&ctx, id, &o, &mut w).await;
        }
        loop {
            let data = w.recv().await?;
            if !current(&ctx, id, &o) {
                return Err(CHANGED);
            }
            let _guard = ctx.mutations.try_read().map_err(|_| CHANGED)?;
            match lane {
                "input" => {
                    let req: Request = serde_json::from_slice(&data).map_err(|_| BROKEN)?;
                    if req.id != id
                        || !matches!(
                            req.action.as_str(),
                            "input" | "pause" | "take" | "resume" | "release" | "stop"
                        )
                    {
                        return Err(CHANGED);
                    }
                    let reply = sharing_api::handle(&ctx, &who, req)
                        .await
                        .unwrap_or_else(|reason| json!({"ok":false,"error":reason}));
                    w.write_json(&reply).await?;
                }
                "mcp" => {
                    let req: Value = serde_json::from_slice(&data).map_err(|_| BROKEN)?;
                    if req["method"] != "tools/call" {
                        return Err(CHANGED);
                    }
                    let reply = super::mcp_http_handler(
                        State(ctx.clone()),
                        axum::Extension(who.clone()),
                        Json(req),
                    )
                    .await
                    .into_response();
                    let bytes = axum::body::to_bytes(reply.into_body(), 32 << 20)
                        .await
                        .map_err(|_| BROKEN)?;
                    w.send(bytes.to_vec()).await?;
                }
                _ => return Err(BROKEN),
            }
        }
    };
    tokio::select! {result=work=>result,result=closed=>result}
}

struct Frames {
    wire: Wire,
    sent: std::collections::VecDeque<Instant>,
}
impl Frames {
    async fn next(&mut self, r: &Request) -> Result<Value> {
        let target = Viewport {
            monitor: r.monitor,
            width: r.width,
        };
        if self.sent.is_empty() {
            let now = Instant::now();
            self.wire.write_json(&target).await?;
            self.sent.extend([now, now]);
        }
        loop {
            let bytes = self.wire.recv().await?;
            let started = self.sent.pop_front().ok_or(BROKEN)?;
            let (mut meta, jpeg) = v3::split(&bytes).ok_or(BROKEN)?;
            if started.elapsed() >= share::FRAME_AGE {
                return Err("画面已过期");
            }
            self.sent.push_back(Instant::now());
            self.wire.write_json(&target).await?;
            if !jpeg.is_empty() {
                if meta["monitor"] != r.monitor {
                    continue;
                }
                meta["image"] = json!(B64.encode(jpeg));
            }
            return Ok(meta);
        }
    }
}

// A cancelled round trip drops the socket, so a later command can never consume
// the wrong reply. In particular, input is never replayed after disconnect.
struct Rpc(AsyncMutex<Option<Wire>>);
impl Rpc {
    async fn call(&self, v: &impl Serialize, limit: Duration) -> Result<Value> {
        let mut guard = self.0.try_lock().map_err(|_| "通道正在处理上一次操作")?;
        let mut wire = guard.take().ok_or(BROKEN)?;
        let reply = timeout(limit, async {
            wire.write_json(v).await?;
            wire.read_json::<Value>().await
        })
        .await
        .map_err(|_| "操作结果未知，请先检查画面，勿重发")??;
        *guard = Some(wire);
        Ok(reply)
    }
}
struct Channels {
    offer: Offer,
    direct: bool,
    video: AsyncMutex<Frames>,
    input: Rpc,
    mcp: Rpc,
}
impl Channels {
    async fn connect(base: Option<&str>, offer: Offer) -> Result<Arc<Self>> {
        let (video, input, mcp) = timeout(SETUP, async {
            tokio::try_join!(
                open(base, "video", &offer),
                open(base, "input", &offer),
                open(base, "mcp", &offer)
            )
        })
        .await
        .map_err(|_| BROKEN)??;
        Ok(Arc::new(Self {
            offer,
            direct: base.is_none(),
            video: AsyncMutex::new(Frames {
                wire: video,
                sent: Default::default(),
            }),
            input: Rpc(AsyncMutex::new(Some(input))),
            mcp: Rpc(AsyncMutex::new(Some(mcp))),
        }))
    }
}

async fn test_lan(client: &reqwest::Client, o: &Offer) -> Option<u64> {
    let nonce = Uuid::new_v4();
    let start = Instant::now();
    let url = format!("http://{}/api/v3/probe", o.address().ok()?);
    let answer: Value = client
        .get(url)
        .header("x-lk-nonce", nonce.to_string())
        .header("x-lk-proof", o.proof("probe", nonce))
        .timeout(Duration::from_millis(700))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    (answer["proof"] == o.proof("peer", nonce)).then(|| (start.elapsed().as_millis() as u64).max(1))
}

#[derive(Default)]
struct Route {
    channels: Option<Arc<Channels>>,
    lan_ms: Option<u64>,
    dismissed: bool,
    reason: Option<&'static str>,
    explicit_relay: bool,
}
#[derive(Default)]
pub(super) struct Transport {
    inner: Mutex<Route>,
    pub capable: AtomicBool,
    switching: AtomicBool,
}
struct Switch<'a>(&'a AtomicBool);
impl Drop for Switch<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release)
    }
}

impl Transport {
    pub fn active(&self) -> bool {
        self.inner.lock().channels.is_some()
    }
    pub fn status(&self) -> Value {
        let s = self.inner.lock();
        let mode = match &s.channels {
            None => "v2",
            Some(c) if c.direct => "lan",
            Some(_) => "relay",
        };
        json!({"transport":mode,"lanMs":s.lan_ms,"offerLan":mode=="relay" && s.lan_ms.is_some() && !s.dismissed,
            "routeNote":s.reason,"cloudPair":s.channels.as_ref().is_some_and(|c|c.offer.cloud),"pinnedRelay":s.explicit_relay})
    }
    pub fn decorate(&self, v: &mut Value) {
        if let Some(doc) = v.as_object_mut() {
            doc.extend(self.status().as_object().unwrap().clone());
        }
    }
    pub fn enable(&self, enabled: bool) {
        self.capable.store(enabled, Ordering::Release);
    }
    pub fn start_once(&self) -> bool {
        self.capable.swap(false, Ordering::AcqRel)
    }
    pub fn fallback(&self, reason: &'static str, reconnect: bool) {
        let mut s = self.inner.lock();
        s.channels = None;
        s.lan_ms = None;
        s.dismissed = true;
        s.reason = Some(reason);
        self.enable(reconnect);
    }
    pub async fn connect(
        self: &Arc<Self>,
        client: &reqwest::Client,
        url: &str,
        info: &Value,
    ) -> Result<()> {
        let o: Offer = serde_json::from_value(info["offer"].clone()).map_err(|_| BROKEN)?;
        let base = if o.cloud {
            Some(url.rsplit_once("/relay/").ok_or(BROKEN)?.0)
        } else {
            None
        };
        let ch = Channels::connect(base, o.clone()).await?;
        self.inner.lock().channels = Some(ch);
        if o.cloud && o.lan.is_some() {
            let (this, client) = (Arc::downgrade(self), client.clone());
            tokio::spawn(async move {
                loop {
                    {
                        let Some(link) = this.upgrade() else { break };
                        let s = link.inner.lock();
                        if !s
                            .channels
                            .as_ref()
                            .is_some_and(|p| p.offer.pipe == o.pipe && !p.direct)
                        {
                            break;
                        }
                    }
                    let result = test_lan(&client, &o).await;
                    {
                        let Some(link) = this.upgrade() else { break };
                        let mut s = link.inner.lock();
                        if !s
                            .channels
                            .as_ref()
                            .is_some_and(|p| p.offer.pipe == o.pipe && !p.direct)
                        {
                            break;
                        }
                        s.lan_ms = result;
                    }
                    sleep(Duration::from_secs(12)).await;
                }
            });
        }
        Ok(())
    }
    pub async fn choose(&self, preference: &str, ai: bool) -> Result<Value> {
        if preference == "status" {
            return Ok(self.status());
        }
        if self.switching.swap(true, Ordering::AcqRel) {
            return Err("正在切换线路");
        }
        let _switch = Switch(&self.switching);
        let pre = {
            let mut s = self.inner.lock();
            let c = s.channels.clone().ok_or("实时通道尚未建立")?;
            if ai && s.explicit_relay && preference != "relay" {
                return Err("用户已选择保留中继");
            }
            match preference {
                "relay" if !c.direct => {
                    s.dismissed = true;
                    // A repeated MCP request must not clear the human choice.
                    s.explicit_relay |= !ai;
                    None
                }
                "relay" if c.offer.cloud => {
                    s.dismissed = true;
                    s.explicit_relay = !ai;
                    s.channels = None;
                    s.lan_ms = None;
                    s.reason = None;
                    self.enable(true);
                    None
                }
                "lan" if c.direct => None,
                "lan" if s.lan_ms.is_some() => Some(c),
                "auto" if !c.direct && s.lan_ms.is_some() => Some(c),
                "auto" => None,
                _ => return Err("目标线路不可用"),
            }
        };
        if let Some(prev) = pre {
            let ch = Channels::connect(None, prev.offer.clone()).await?;
            let mut s = self.inner.lock();
            if !s.channels.as_ref().is_some_and(|c| Arc::ptr_eq(c, &prev)) {
                return Err(CHANGED);
            }
            s.channels = Some(ch);
            s.dismissed = true;
            s.reason = None;
        }
        Ok(self.status())
    }
    pub async fn send(&self, r: &Request) -> Option<Result<Value>> {
        let c = self.inner.lock().channels.clone()?;
        if r.action == "frame" {
            let result = timeout(Duration::from_millis(1150), async {
                c.video.lock().await.next(r).await
            })
            .await
            .unwrap_or(Err(BROKEN));
            let mut route = self.inner.lock();
            if !route.channels.as_ref().is_some_and(|x| Arc::ptr_eq(x, &c)) {
                return Some(Ok(json!({"ok":true})));
            }
            if result.is_err() {
                route.channels = None;
                route.lan_ms = None;
                route.reason = Some(if c.direct {
                    "直连中断，已切回中继"
                } else {
                    "推流中断，已使用兼容模式"
                });
                route.dismissed = true;
                self.enable(c.direct && c.offer.cloud);
                // End this read before starting a compatibility request. Joining
                // two round trips can make even a fresh fallback frame expire.
                return Some(Ok(json!({"ok":true,"recovering":true})));
            }
            Some(result)
        } else {
            Some(c.input.call(r, Duration::from_secs(5)).await)
        }
    }
    pub async fn ai_call(&self, rpc: &Value) -> Result<Value> {
        let c = self.inner.lock().channels.clone().ok_or(CHANGED)?;
        c.mcp.call(rpc, Duration::from_secs(43)).await
    }
}
