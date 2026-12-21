//! Optional viewer for an existing local VNC desktop. No remote host or
//! port parameters, no server-side passwords, no API for MCP or CLI.
use super::*;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{OwnedMutexGuard, oneshot},
    time::timeout,
};

const TICKET_TTL: Duration = Duration::from_secs(10);
const LOCAL_DISPLAY: &str = "127.0.0.1:5900";

pub struct Display {
    pub enabled: bool,
    slot: Mutex<Option<Slot>>,
}
struct Slot {
    ticket: String,
    issued: Instant,
    _lease: OwnedMutexGuard<()>,
    cancel: Option<oneshot::Sender<()>>,
}

impl Display {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            slot: Mutex::new(None),
        }
    }
    pub fn close(&self) {
        self.slot.lock().take();
    }
    pub fn expire(&self) {
        let mut s = self.slot.lock();
        if let Some(slot) = s.as_ref() {
            let finished = match &slot.cancel {
                Some(sender) => sender.is_closed(),
                None => slot.issued.elapsed() >= TICKET_TTL,
            };
            if finished {
                s.take();
            }
        }
    }
    pub fn action(&self, app: &Console, b: &mut Browser, body: Value) -> Response {
        if !self.enabled {
            return StatusCode::NOT_FOUND.into_response();
        }
        let Some(op) = body["op"].as_str() else {
            return invalid();
        };
        if body.as_object().is_none_or(|v| v.len() != 1) {
            return invalid();
        }
        match op {
            "open" => {
                if b.foreground || app.ssh.is_active() {
                    return error(StatusCode::CONFLICT, "请先断开 SSH 并离开工作台。");
                }
                self.close();
                let Ok(lease) = app.gate.clone().try_lock_owned() else {
                    return error(StatusCode::CONFLICT, "本机控制权已被占用。");
                };
                let ticket = format!("lk.{}", auth::secret());
                *self.slot.lock() = Some(Slot {
                    ticket: ticket.clone(),
                    issued: Instant::now(),
                    _lease: lease,
                    cancel: None,
                });
                b.seen = Instant::now();
                Json(json!({"ticket":ticket})).into_response()
            }
            "close" => {
                self.close();
                StatusCode::NO_CONTENT.into_response()
            }
            _ => invalid(),
        }
    }
}

pub async fn connect(
    State(app): State<Shared>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !app.display.enabled || unique(&headers, "origin") != Some(ORIGIN) {
        return unauthorized();
    }
    let Some(ticket) = unique(&headers, "sec-websocket-protocol") else {
        return unauthorized();
    };
    let (cancel, stop) = oneshot::channel();
    {
        let mut s = app.display.slot.lock();
        let Some(slot) = s.as_mut() else {
            return unauthorized();
        };
        if slot.cancel.is_some()
            || slot.issued.elapsed() >= TICKET_TTL
            || !auth::matches(ticket, &slot.ticket)
        {
            return unauthorized();
        }
        slot.ticket.clear();
        slot.cancel = Some(cancel);
    }
    upgrade
        .protocols([ticket.to_string()])
        .max_frame_size(256 * 1024)
        .max_message_size(256 * 1024)
        .on_upgrade(move |ws| async move {
            tokio::select! {
                biased;
                _=stop=>(),
                _=viewer(ws)=>(),
            }
        })
}

async fn viewer(mut ws: WebSocket) -> io::Result<()> {
    // Do not forward a single browser byte to a service that is not RFB.
    let (mut stream, hello) = timeout(Duration::from_secs(5), async {
        let mut stream = TcpStream::connect(LOCAL_DISPLAY).await?;
        let mut hello = [0; 12];
        stream.read_exact(&mut hello).await?;
        Ok::<_, io::Error>((stream, hello))
    })
    .await??;
    if !matches!(
        &hello,
        b"RFB 003.003\n" | b"RFB 003.007\n" | b"RFB 003.008\n"
    ) {
        return Ok(());
    }
    stream.set_nodelay(true)?;
    ws.send(Message::Binary(hello.to_vec().into()))
        .await
        .map_err(io::Error::other)?;
    let mut bytes = vec![0; 64 * 1024];
    loop {
        tokio::select! {
            n=stream.read(&mut bytes)=>{
                let n=n?;
                if n==0 {break;}
                ws.send(Message::Binary(bytes[..n].to_vec().into())).await.map_err(io::Error::other)?;
            }
            msg=ws.recv()=>match msg {
                Some(Ok(Message::Binary(input)))=>stream.write_all(&input).await?,
                Some(Ok(Message::Ping(_)|Message::Pong(_)))=>(),
                _=>break,
            },
        }
    }
    Ok(())
}
