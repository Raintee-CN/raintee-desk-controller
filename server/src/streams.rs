//! Ephemeral, one-to-one rendezvous. Control and video never share a writer.
use crate::relay::Relay;
use axum::{
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use lingkong_protocol::v3::LANES;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Hash, PartialEq, Eq, Clone)]
struct Key {
    device: String,
    ticket: Uuid,
    lane: usize,
}
enum Slot {
    Waiting {
        host: bool,
        tx: oneshot::Sender<WebSocket>,
    },
    Active,
}
#[derive(Default)]
pub struct Streams {
    slots: Mutex<HashMap<Key, Slot>>,
    bytes: [AtomicU64; 3],
}

impl Streams {
    pub fn counts(&self) -> serde_json::Value {
        let slots = self.slots.lock();
        let mut counts = [0; 3];
        for (k, v) in slots.iter() {
            if matches!(v, Slot::Active) {
                counts[k.lane] += 1;
            }
        }
        serde_json::json!({"video":counts[0],"input":counts[1],"mcp":counts[2],
            "bytes":self.bytes.each_ref().map(|x|x.load(Relaxed))})
    }
}

pub async fn upgrade(
    State(relay): State<Relay>,
    Path((role, lane)): Path<(String, String)>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let host = match role.as_str() {
        "agent" => true,
        "viewer" => false,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let Some(lane) = LANES.iter().position(|item| *item == lane) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let read = |key: &str| {
        headers
            .get(key)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    let device = read("x-lingkong-device");
    let Ok(ticket) = Uuid::parse_str(read("x-lingkong-pipe")) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if ticket.is_nil() || !relay.online(device) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let key = Key {
        device: device.to_owned(),
        ticket,
        lane,
    };
    ws.max_message_size([9 << 20, 64 << 10, 32 << 20][lane])
        .on_upgrade(move |s| rendezvous(relay, key, host, s))
}

async fn rendezvous(relay: Relay, key: Key, host: bool, socket: WebSocket) {
    let streams = relay.streams();
    let (tx, rx) = oneshot::channel();
    {
        let mut slots = streams.slots.lock();
        if let Some(slot) = slots.get_mut(&key) {
            if matches!(slot,Slot::Waiting{host:other,..} if *other!=host)
                && let Slot::Waiting { tx, .. } = std::mem::replace(slot, Slot::Active)
            {
                let _ = tx.send(socket);
            }
            return;
        }
        if slots.len() >= 2048 {
            return;
        }
        slots.insert(key.clone(), Slot::Waiting { host, tx });
    }
    if let Ok(Ok(other)) = tokio::time::timeout(Duration::from_secs(5), rx).await {
        let (agent, viewer) = if host {
            (socket, other)
        } else {
            (other, socket)
        };
        let (mut aw, mut ar) = agent.split();
        let (mut vw, mut vr) = viewer.split();
        let count = &streams.bytes[key.lane];
        let downstream = async {
            while let Some(Ok(m)) = ar.next().await {
                match m {
                    Message::Binary(b) => {
                        let len = b.len();
                        if vw.send(Message::Binary(b)).await.is_err() {
                            break;
                        }
                        count.fetch_add(len as u64, Relaxed);
                    }
                    Message::Ping(_) | Message::Pong(_) => {}
                    _ => break,
                }
            }
        };
        let upstream = async {
            while let Some(Ok(m)) = vr.next().await {
                match m {
                    Message::Binary(b) => {
                        if b.len() > [1024, 64 << 10, 2 << 20][key.lane] {
                            break;
                        }
                        let len = b.len();
                        if aw.send(Message::Binary(b)).await.is_err() {
                            break;
                        }
                        count.fetch_add(len as u64, Relaxed);
                    }
                    Message::Ping(_) | Message::Pong(_) => {}
                    _ => break,
                }
            }
        };
        tokio::select! {_=downstream=>{},_=upstream=>{}}
    }
    streams.slots.lock().remove(&key);
}
