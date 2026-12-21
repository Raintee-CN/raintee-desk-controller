//! Framed messages over private child pipes. Both cancellation and traffic
//! are scoped to one connection generation, including late EOF/exit events.
use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Reply {
    Ready,
    Error { message: String },
    Output { id: String, data: String },
    Exit { id: String, code: i32 },
}

fn plain(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| {
            matches!(c, '\n' | '\t')
                || (!c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        })
        .collect()
}
impl Desk {
    fn current(&self, id: Uuid) -> bool {
        self.live.as_ref().is_some_and(|s| s.id == id)
    }
    pub(super) fn reply(&mut self, id: Uuid, event: Reply) -> Result<(), &'static str> {
        if !self.current(id) {
            return Ok(());
        }
        match event {
            Reply::Ready if self.phase == Phase::Connecting => {
                self.phase = Phase::Paused;
                self.event("notice", "主机指纹验证通过 · SSH 已连接，等待本机授权");
            }
            Reply::Ready => return Err(FAILED),
            Reply::Error { message } => self.close(Some(message.chars().take(160).collect())),
            Reply::Output { id, data } => {
                let payload = STANDARD.decode(&data).map_err(|_| FAILED)?;
                if id == "manual" {
                    if self.phase == Phase::Manual {
                        self.event("manual", data);
                    }
                } else {
                    let job = self
                        .live
                        .as_mut()
                        .and_then(|s| s.job.as_mut())
                        .ok_or(FAILED)?;
                    if id != job.id.to_string() || job.output.len() + payload.len() > 65536 {
                        return Err(FAILED);
                    }
                    if job.sender.is_some() {
                        job.output.extend_from_slice(&payload);
                        self.event("ai", plain(&payload));
                    }
                }
            }
            Reply::Exit { id, code } if id == "manual" => {
                // Drop the PTY replay buffer as soon as the shell closes.
                self.events.retain(|evt| evt.kind != "manual");
                self.bytes = self.events.iter().map(|e| e.text.len() + 64).sum();
                self.event("notice", format!("人工终端已结束 · 退出码 {code}"));
                match self.phase {
                    Phase::Returning => self.enable_ai()?,
                    Phase::Manual | Phase::Pausing => self.phase = Phase::Paused,
                    _ => return Err(FAILED),
                }
            }
            Reply::Exit { id, code } => {
                let job = self
                    .live
                    .as_mut()
                    .and_then(|s| s.job.take())
                    .ok_or(FAILED)?;
                if id != job.id.to_string() {
                    return Err(FAILED);
                }
                if let Some(tx) = job.sender {
                    let result = match code {
                        0 => {
                            json!({"ok":true,"task":job.name,"code":code,"output":plain(&job.output)})
                        }
                        124 => denied("SSH 查询超时，已停止等待。"),
                        125 => denied("SSH 输出超过 64 KiB，已停止查询。"),
                        _ => denied(&format!(
                            "SSH 查询未成功，退出码 {code}。请检查目标系统是否支持此查询。"
                        )),
                    };
                    let _ = tx.send(result);
                }
                self.event("notice", format!("AI 查询已结束 · 退出码 {code}"));
                if self.phase == Phase::Taking {
                    self.start_manual()?;
                }
            }
        }
        Ok(())
    }
}

pub(super) async fn supervise(
    service: Service,
    id: Uuid,
    rx: mpsc::Receiver<Value>,
    stop: oneshot::Receiver<()>,
) {
    let result = run(&service, id, rx, stop).await;
    let mut d = service.0.lock();
    if d.current(id) {
        d.close(Some(result.err().unwrap_or(FAILED).into()));
    }
}

async fn run(
    service: &Service,
    id: Uuid,
    mut rx: mpsc::Receiver<Value>,
    mut stop: oneshot::Receiver<()>,
) -> Result<(), &'static str> {
    const START: &str = "无法打开同目录的 lingkong-ssh，请检查安装是否完整。";
    let helper = format!("lingkong-ssh{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe()
        .map_err(|_| START)?
        .with_file_name(&helper);
    // cargo test binaries live one level below the debug sidecar.
    #[cfg(test)]
    let exe = exe
        .parent()
        .and_then(|p| p.parent())
        .ok_or(START)?
        .join(helper);
    let mut cmd = Command::new(&exe);
    cmd.current_dir(exe.parent().ok_or(START)?)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear();
    #[cfg(windows)]
    for name in ["SystemRoot", "WINDIR", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.spawn().map_err(|_| START)?;
    let mut input = child.stdin.take().ok_or(START)?;
    let mut replies = BufReader::new(child.stdout.take().ok_or(START)?).lines();
    let writer = async move {
        while let Some(msg) = rx.recv().await {
            let mut line = serde_json::to_vec(&msg).map_err(|_| FAILED)?;
            drop(msg);
            line.push(b'\n');
            let written = input.write_all(&line).await;
            line.fill(0);
            written.map_err(|_| FAILED)?;
        }
        Ok(())
    };
    tokio::pin!(writer);
    let mut timer = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            biased;
            _=&mut stop=>return Ok(()),
            res=&mut writer=>return res,
            _=timer.tick()=>{
                let mut d=service.0.lock();
                if !d.current(id){return Ok(())}
                d.expire();
            }
            next=replies.next_line()=>{
                let line=next.map_err(|_|FAILED)?.ok_or(FAILED)?;
                if line.len()>128*1024{return Err(FAILED)}
                let reply=serde_json::from_str(&line).map_err(|_|FAILED)?;
                service.0.lock().reply(id,reply)?;
            }
        }
    }
}
