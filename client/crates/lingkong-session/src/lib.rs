//! Local authorization, exclusive control, and helper supervision for one SSH
//! session. Only the local GUI can open a connection or approve a handoff.
//! MCP/CLI can submit only a typed probe.
mod profiles;
#[cfg(test)]
mod tests;
mod transport;

use base64::{Engine, engine::general_purpose::STANDARD};
use parking_lot::Mutex;
use profiles::Profile;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{OwnedMutexGuard, mpsc, oneshot};
use uuid::Uuid;

pub const BUSY: &str = "请先结束本机桌面控制或共享，再打开 SSH。";
const STALE: &str = "SSH 控制权已变更，请重新查看状态并由用户确认。";
const FAILED: &str = "SSH 连接已中断，请重新连接。";
const LIMIT: usize = 256 * 1024;
const TTL: Duration = Duration::from_secs(600);

fn denied(msg: &str) -> Value {
    json!({"ok":false,"error":msg})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub op: String,
    #[serde(default)]
    after: u64,
    id: Option<String>,
    profile: Option<Profile>,
    session: Option<Uuid>,
    passphrase: Option<String>,
    token: Option<String>,
    cols: Option<u16>,
    rows: Option<u16>,
    data: Option<String>,
}
impl Request {
    pub fn needs_focus(&self) -> bool {
        matches!(
            self.op.as_str(),
            "connect" | "grant" | "take" | "save" | "delete" | "input"
        )
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Task {
    Uptime,
    Memory,
    Disk,
    Load,
}
impl Task {
    fn spec(self) -> (&'static str, &'static str) {
        match self {
            Self::Uptime => ("uptime", "uptime"),
            Self::Memory => ("memory", "free -h"),
            Self::Disk => ("disk", "df -h /"),
            Self::Load => ("load", "cat /proc/loadavg"),
        }
    }
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum AiRequest {
    Status {},
    Run { grant: Uuid, task: Task },
}
struct Job {
    id: Uuid,
    name: &'static str,
    sender: Option<oneshot::Sender<Value>>,
    output: Vec<u8>,
    started: Instant,
}
#[derive(PartialEq, Eq, Clone, Copy, serde::Serialize, Debug)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Idle,
    Connecting,
    Paused,
    Ai,
    Taking,
    Manual,
    Returning,
    // The GUI still waits for the PTY to close, but AI is no longer approved.
    #[serde(rename = "returning")]
    Pausing,
}
#[derive(serde::Serialize)]
struct Event {
    seq: u64,
    kind: &'static str,
    text: String,
}

struct Session {
    id: Uuid,
    profile: String,
    tx: mpsc::Sender<Value>,
    // Dropping the sender cancels the supervisor, including a blocked write.
    _cancel: oneshot::Sender<()>,
    grant: Option<Uuid>,
    activity: Instant,
    job: Option<Job>,
    size: (u16, u16),
}
struct Desk {
    path: PathBuf,
    profiles: Vec<Profile>,
    load_error: Option<&'static str>,
    error: Option<String>,
    phase: Phase,
    live: Option<Session>,
    seq: u64,
    bytes: usize,
    events: VecDeque<Event>,
    // The same exclusive lease used by local CUA, capture, sharing
    // and the installer. Held through approval prompts and manual entry.
    guard: Option<OwnedMutexGuard<()>>,
    tab: bool,
}
impl Desk {
    fn load(path: PathBuf) -> Self {
        let result = profiles::read(&path);
        let load_error = result.as_ref().err().copied();
        Self {
            path,
            profiles: result.unwrap_or_default(),
            load_error,
            error: None,
            phase: Phase::Idle,
            live: None,
            seq: 0,
            bytes: 0,
            events: VecDeque::new(),
            guard: None,
            tab: false,
        }
    }
    fn event(&mut self, kind: &'static str, text: impl Into<String>) {
        let text = text.into();
        self.seq += 1;
        self.bytes += text.len() + 64;
        self.events.push_back(Event {
            seq: self.seq,
            kind,
            text,
        });
        while self.bytes > LIMIT {
            if let Some(entry) = self.events.pop_front() {
                self.bytes -= entry.text.len() + 64;
            } else {
                break;
            }
        }
    }
    fn snapshot(&self, after: u64) -> Value {
        let events: Vec<_> = self.events.iter().filter(|e| e.seq > after).collect();
        let live = self.live.as_ref();
        json!({"profiles":self.profiles,"phase":self.phase,"active":live.map(|s|&s.profile),
        "session":live.map(|s|s.id),"job":live.and_then(|s|s.job.as_ref()).map(|j|j.name),
        "events":events,"cursor":self.seq,"error":self.load_error.or(self.error.as_deref())})
    }
    fn status(&self) -> Value {
        let mut out = json!({"ok":true,"phase":self.phase,"job":null});
        if let (Phase::Ai, Some(s)) = (self.phase, &self.live) {
            out["grant"] = json!(s.grant);
            out["profile"] = json!(
                self.profiles
                    .iter()
                    .find(|p| p.id == s.profile)
                    .map(|p| &p.name)
            );
            out["job"] = json!(s.job.as_ref().map(|j| j.name));
        }
        out
    }
    fn edit(&mut self, r: Request) -> Result<(), &'static str> {
        if self.live.is_some() {
            return Err("请先断开 SSH 连接。");
        }
        if let Some(msg) = self.load_error {
            return Err(msg);
        }
        let mut next = self.profiles.clone();
        if r.op == "delete" {
            let id = r.id.ok_or(STALE)?;
            next.retain(|p| p.id != id);
            if next.len() == self.profiles.len() {
                return Err(STALE);
            }
        } else {
            let mut p = r.profile.ok_or("缺少 SSH 连接信息。")?;
            p.validate()?;
            if p.id.is_empty() {
                p.id = Uuid::new_v4().to_string();
                next.push(p);
            } else {
                let pos = next.iter().position(|old| old.id == p.id).ok_or(STALE)?;
                next[pos] = p;
            }
        }
        profiles::write(&self.path, &next)?;
        self.profiles = next;
        self.error = None;
        Ok(())
    }
    fn send(&mut self, value: Value) -> Result<(), &'static str> {
        if self.live.as_ref().ok_or(STALE)?.tx.try_send(value).is_err() {
            self.close(Some("SSH 输入阻塞，连接已安全断开。".into()));
            return Err(FAILED);
        }
        Ok(())
    }
    fn close(&mut self, error: Option<String>) {
        if let Some(tx) = self.live.take().and_then(|s| s.job).and_then(|j| j.sender) {
            let _ = tx.send(denied(FAILED));
        }
        self.phase = Phase::Idle;
        self.events.clear();
        self.bytes = 0;
        self.error = error;
        if !self.tab {
            self.guard = None;
        }
    }
    fn connect(&mut self, r: Request, svc: &Service) -> Result<(), &'static str> {
        if self.live.is_some() {
            return Err("请先断开已有会话。");
        }
        let profile = self
            .profiles
            .iter()
            .find(|p| Some(&p.id) == r.id.as_ref())
            .ok_or(STALE)?;
        profile.validate()?;
        let mut hello = json!({"op":"connect","host":profile.host,"port":profile.port,
            "user":profile.user,"fingerprint":profile.fingerprint,"keyPath":profile.key_path});
        if let Some(relay) = &profile.relay {
            let token = r
                .token
                .filter(|t| !t.trim().is_empty() && t.len() <= 4096)
                .ok_or("请输入本次连接的 SSH 中继令牌。")?;
            hello["relay"] = json!({"address":relay.address,"agent":relay.agent,"caPath":relay.ca_path,"token":token});
        }
        if let Some(password) = r.passphrase {
            if password.len() > 4096 {
                return Err("私钥口令过长。");
            }
            hello["passphrase"] = Value::String(password);
        }
        let id = Uuid::new_v4();
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| "SSH 运行环境未就绪。")?;
        let (tx, rx) = mpsc::channel(48);
        let (cancel, stop) = oneshot::channel();
        tx.try_send(hello).map_err(|_| FAILED)?;
        self.live = Some(Session {
            id,
            profile: profile.id.clone(),
            tx,
            _cancel: cancel,
            grant: None,
            activity: Instant::now(),
            job: None,
            size: (96, 26),
        });
        self.phase = Phase::Connecting;
        self.error = None;
        self.event("notice", "正在核验主机指纹并连接…");
        runtime.spawn(transport::supervise(svc.clone(), id, rx, stop));
        Ok(())
    }
    fn begin(&mut self, grant: Uuid, task: Task) -> Result<oneshot::Receiver<Value>, &'static str> {
        self.expire();
        let s = self.live.as_mut().ok_or(STALE)?;
        if self.phase != Phase::Ai || s.grant != Some(grant) {
            return Err(STALE);
        }
        if s.job.is_some() {
            return Err("上一项 SSH 查询尚未结束，请等待。");
        }
        let id = Uuid::new_v4();
        let (name, command) = task.spec();
        let (sender, rx) = oneshot::channel();
        s.activity = Instant::now();
        s.job = Some(Job {
            id,
            name,
            sender: Some(sender),
            output: vec![],
            started: s.activity,
        });
        self.event("ai", format!("$ {command}\n"));
        self.send(json!({"op":"ai","id":id,"task":name}))?;
        Ok(rx)
    }
    fn stop(&mut self) -> Result<(), &'static str> {
        let s = self.live.as_mut().ok_or(STALE)?;
        if let Some(tx) = s.job.as_mut().and_then(|j| j.sender.take()) {
            let _ = tx.send(denied("本次 SSH 查询已由用户中止。"));
            self.event("notice", "正在中止 AI 查询…");
            self.send(json!({"op":"stop"}))?;
        }
        Ok(())
    }
    fn pause_ai(&mut self) -> Result<(), &'static str> {
        match self.phase {
            Phase::Ai => {
                self.live.as_mut().ok_or(STALE)?.grant = None;
                self.phase = Phase::Paused;
                self.stop()?;
                self.event("notice", "AI 已暂停");
            }
            Phase::Returning => {
                self.phase = Phase::Pausing;
                self.event("notice", "已取消交还 AI");
            }
            _ => {}
        }
        Ok(())
    }
    fn enable_ai(&mut self) -> Result<(), &'static str> {
        let s = self.live.as_mut().ok_or(STALE)?;
        if s.job.is_some() {
            return Err("正在等待上一项操作结束。");
        }
        s.grant = Some(Uuid::new_v4());
        s.activity = Instant::now();
        self.phase = Phase::Ai;
        self.event("notice", "已授权 AI 只读查询 · 10 分钟无操作后自动暂停");
        Ok(())
    }
    fn start_manual(&mut self) -> Result<(), &'static str> {
        let (cols, rows) = self.live.as_ref().ok_or(STALE)?.size;
        self.send(json!({"op":"manual","cols":cols,"rows":rows}))?;
        self.phase = Phase::Manual;
        self.event("notice", "人工独占 · 已撤销 AI 授权");
        Ok(())
    }
    fn expire(&mut self) {
        let Some(s) = self.live.as_ref() else { return };
        let elapsed = s.activity.elapsed();
        if (self.phase == Phase::Connecting && elapsed > Duration::from_secs(45))
            || (matches!(
                self.phase,
                Phase::Taking | Phase::Returning | Phase::Pausing
            ) && elapsed > Duration::from_secs(8))
            || s.job
                .as_ref()
                .is_some_and(|j| j.started.elapsed() > Duration::from_secs(31))
        {
            self.close(Some("SSH 响应超时，连接已断开。".to_owned()));
        } else if self.phase == Phase::Ai && elapsed >= TTL && s.job.is_none() {
            self.live.as_mut().unwrap().grant = None;
            self.phase = Phase::Paused;
            self.event("notice", "AI 授权已到期");
        }
    }
    fn control(&mut self, r: Request) -> Result<(), &'static str> {
        let s = self.live.as_mut().ok_or(STALE)?;
        if Some(s.id) != r.session {
            return Err(STALE);
        }
        let size = || {
            let c = r.cols.unwrap_or(96);
            let h = r.rows.unwrap_or(26);
            if !(1..=500).contains(&c) || !(1..=300).contains(&h) {
                Err("无效的终端尺寸。")
            } else {
                Ok((c, h))
            }
        };
        match (self.phase, r.op.as_str()) {
            (_, "disconnect") => {
                self.close(None);
                Ok(())
            }
            (Phase::Paused, "grant") => self.enable_ai(),
            (Phase::Manual, "grant") => {
                self.phase = Phase::Returning;
                s.activity = Instant::now();
                self.send(json!({"op":"endManual"}))
            }
            (Phase::Ai | Phase::Returning, "pause") => self.pause_ai(),
            (Phase::Ai, "stop") => self.stop(),
            (Phase::Paused | Phase::Ai, "take") => {
                s.size = size()?;
                s.grant = None;
                s.activity = Instant::now();
                self.phase = Phase::Taking;
                if s.job.is_some() {
                    self.stop()
                } else {
                    self.start_manual()
                }
            }
            (Phase::Manual, "input") => {
                let data = r.data.ok_or("缺少终端输入。")?;
                if data.is_empty()
                    || data.len() > 21848
                    || !STANDARD.decode(&data).is_ok_and(|b| b.len() <= 16384)
                {
                    return Err("终端输入无效或过长。");
                }
                self.send(json!({"op":"input","data":data}))
            }
            (Phase::Manual, "resize") => {
                let (cols, rows) = size()?;
                self.send(json!({"op":"resize","cols":cols,"rows":rows}))
            }
            _ => Err(STALE),
        }
    }
}

/// Single local controller shared by the GUI and its restricted MCP/CLI endpoint.
#[derive(Clone)]
pub struct Service(Arc<Mutex<Desk>>);
impl Service {
    pub fn new(dir: PathBuf) -> Self {
        Self(Arc::new(Mutex::new(Desk::load(
            dir.join("ssh-profiles.json"),
        ))))
    }

    /// A protected profile editor or a live session excludes local automation.
    pub fn is_active(&self) -> bool {
        let d = self.0.lock();
        d.guard.is_some() || d.live.is_some()
    }

    /// Revoke access on loss of GUI supervision, including a pending handoff.
    pub fn pause_ai(&self) {
        // A full or disconnected input pipe closes the session in Desk::send.
        let _ = self.0.lock().pause_ai();
    }

    pub fn end(&self, release: bool) {
        let mut d = self.0.lock();
        if release {
            d.tab = false;
        }
        d.close(None);
    }

    /// The caller authenticates the local GUI, verifies foreground requirements
    /// and supplies a non-blocking acquire operation for the local device lease.
    /// Connecting starts the helper on the current Tokio runtime.
    pub fn control(
        &self,
        request: Request,
        acquire: impl FnOnce() -> Result<OwnedMutexGuard<()>, &'static str>,
    ) -> Result<Value, String> {
        let mut d = self.0.lock();
        let after = request.after;
        d.expire();
        match request.op.as_str() {
            "status" => {}
            "release" => {
                d.tab = false;
                d.pause_ai()?;
                if d.live.is_none() {
                    d.guard = None;
                }
            }
            "protect" => {
                if d.guard.is_none() {
                    d.guard = Some(acquire()?);
                }
                d.tab = true;
            }
            "pause" | "disconnect" | "stop" => d.control(request)?,
            _ if !d.tab || d.guard.is_none() => return Err(BUSY.into()),
            "save" | "delete" => d.edit(request)?,
            "connect" => d.connect(request, self)?,
            _ => d.control(request)?,
        }
        Ok(d.snapshot(after))
    }

    pub async fn request(&self, req: AiRequest) -> Value {
        let rx = {
            let mut d = self.0.lock();
            d.expire();
            match req {
                AiRequest::Status {} => return d.status(),
                AiRequest::Run { grant, task } => match d.begin(grant, task) {
                    Ok(rx) => rx,
                    Err(msg) => return denied(msg),
                },
            }
        };
        match tokio::time::timeout(Duration::from_secs(33), rx).await {
            Ok(Ok(value)) => value,
            _ => denied(FAILED),
        }
    }
}
