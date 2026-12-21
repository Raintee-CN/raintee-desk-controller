//! Only the local Desktop window can request installation. The webview never
//! supplies a download URL, a file path, a signature or any installer arguments.
use crate::server::ServerCtx;
use parking_lot::Mutex;
use serde::Serialize;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::oneshot;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://github.com/Raintee-CN/raintee-desk-controller/releases";
const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MANAGED_FILES: [&str; 5] = [
    "lingkong.exe",
    "lingkong-mcp.exe",
    "lingkong-cli.exe",
    "lingkong-ssh.exe",
    "WebView2Loader.dll",
];

pub fn installer_running() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join(".lingkong-update.lock")))
        .is_some_and(|file| file.try_exists().unwrap_or(true))
}

fn managed_directory(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(".lingkong-installed")).is_ok_and(|v| v.trim() == CURRENT)
        && MANAGED_FILES.iter().all(|f| dir.join(f).is_file())
}
fn is_managed() -> bool {
    std::env::current_exe().is_ok_and(|p| p.parent().is_some_and(managed_directory))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Ready,
    Installing,
    Error,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    phase: Phase,
    current_version: &'static str,
    version: Option<String>,
    notes: String,
    published_at: Option<String>,
    downloaded: u64,
    total: Option<u64>,
    speed: u64,
    busy: bool,
    error: Option<String>,
    checked_at: Option<String>,
    managed: bool,
}

impl UpdateStatus {
    fn new(managed: bool) -> Self {
        Self {
            phase: Phase::Idle,
            current_version: CURRENT,
            version: None,
            notes: String::new(),
            published_at: None,
            downloaded: 0,
            total: None,
            speed: 0,
            busy: false,
            error: None,
            checked_at: None,
            managed,
        }
    }
    fn can_install(&self, version: &str) -> bool {
        self.managed && self.phase == Phase::Ready && self.version.as_deref() == Some(version)
    }
    fn reset_progress(&mut self) {
        self.downloaded = 0;
        self.total = None;
        self.speed = 0;
    }
}

struct Pending {
    status: UpdateStatus,
    candidate: Option<Update>,
    bytes: Option<Vec<u8>>,
    cancel: Option<oneshot::Sender<()>>,
    generation: u64,
}
impl Pending {
    fn new(managed: bool) -> Self {
        Self {
            status: UpdateStatus::new(managed),
            candidate: None,
            bytes: None,
            cancel: None,
            generation: 0,
        }
    }
    fn fail(&mut self, message: &str) {
        self.status.phase = Phase::Error;
        self.status.error = Some(message.to_owned());
        self.status.reset_progress();
        self.bytes = None;
        self.cancel = None;
    }
    fn begin_check(&mut self) -> Result<u64, String> {
        if !matches!(
            self.status.phase,
            Phase::Idle | Phase::Current | Phase::Error | Phase::Available
        ) {
            return Err("已有更新任务或已验证的安装包。".into());
        }
        self.generation += 1;
        self.candidate = None;
        self.status = UpdateStatus::new(self.status.managed);
        self.status.phase = Phase::Checking;
        Ok(self.generation)
    }
    fn cancel_download(&mut self) -> Result<(), String> {
        if self.status.phase != Phase::Downloading {
            return Err("当前没有可取消的下载。".into());
        }
        self.generation += 1;
        if let Some(tx) = self.cancel.take() {
            let _ = tx.send(());
        }
        self.status.reset_progress();
        self.status.phase = Phase::Available;
        Ok(())
    }
}

#[derive(Clone)]
pub struct UpdateService(Arc<Mutex<Pending>>);
impl UpdateService {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Pending::new(is_managed()))))
    }
    fn snapshot(&self, app: &AppHandle) -> UpdateStatus {
        let mut status = self.0.lock().status.clone();
        status.busy = app
            .try_state::<ServerCtx>()
            .is_none_or(|ctx| ctx.updates_busy());
        status
    }
    fn check(&self, app: AppHandle, automatic: bool) -> Result<(), String> {
        let id = self.0.lock().begin_check()?;
        let service = self.clone();
        tauri::async_runtime::spawn(async move {
            let result = find_release(&app).await;
            let download = {
                let mut state = service.0.lock();
                if state.generation != id {
                    return;
                }
                state.status.checked_at = Some(chrono::Utc::now().to_rfc3339());
                match result {
                    Ok(Some(update)) => {
                        state.status.version = Some(update.version.clone());
                        state.status.notes = update
                            .body
                            .as_deref()
                            .unwrap_or("")
                            .chars()
                            .take(6000)
                            .collect();
                        state.status.published_at =
                            update.raw_json["pub_date"].as_str().map(str::to_owned);
                        state.status.phase = Phase::Available;
                        state.candidate = Some(update);
                        automatic && state.status.managed
                    }
                    Ok(None) => {
                        state.status.phase = Phase::Current;
                        false
                    }
                    Err(e) => {
                        state.fail(e);
                        false
                    }
                }
            };
            if download {
                let _ = service.download();
            }
        });
        Ok(())
    }
    fn download(&self) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        let (id, update) = {
            let mut state = self.0.lock();
            if !state.status.managed || state.status.phase != Phase::Available {
                return Err("请先检查可用的安装版更新。".into());
            }
            let update = state.candidate.clone().ok_or("没有可用版本。")?;
            state.generation += 1;
            state.cancel = Some(tx);
            state.status.phase = Phase::Downloading;
            state.status.reset_progress();
            (state.generation, update)
        };
        let service = self.clone();
        tauri::async_runtime::spawn(async move {
            let result = tokio::select! {
                biased;
                _=rx=>return,
                r=service.download_verified(id,&update)=>r
            };
            let mut state = service.0.lock();
            if state.generation != id {
                return;
            }
            state.cancel = None;
            match result {
                Ok(bytes) => {
                    state.status.speed = 0;
                    state.status.total = Some(bytes.len() as u64);
                    state.status.downloaded = bytes.len() as u64;
                    state.bytes = Some(bytes);
                    state.status.phase = Phase::Ready;
                }
                Err(e) => state.fail(e),
            }
        });
        Ok(())
    }
    // Bound memory even for a response without a Content-Length. No temporary
    // unverified programs are saved. Tauri verifies the signed version and bytes
    // here, and re-verifies the same buffer when install() runs.
    async fn download_verified(&self, id: u64, update: &Update) -> Result<Vec<u8>, &'static str> {
        const NETWORK: &str = "下载未完成，请检查网络后重新检查更新。";
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            if attempt.previous().len() < 5
                && url.scheme() == "https"
                && matches!(
                    url.host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                            | "github-releases.githubusercontent.com"
                    )
                )
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(policy)
            .user_agent("LingKong-Updater")
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|_| NETWORK)?;
        let mut response = client
            .get(update.download_url.as_str())
            .send()
            .await
            .map_err(|_| NETWORK)?;
        if !response.status().is_success() {
            return Err(NETWORK);
        }
        let total = response.content_length();
        if total.is_some_and(|n| n > MAX_BYTES || n == 0) {
            return Err("更新包大小异常，下载已停止。");
        }
        let mut bytes = Vec::new();
        let mut start = Instant::now();
        let mut previous = 0;
        while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
            if bytes.len().saturating_add(chunk.len()) as u64 > MAX_BYTES {
                return Err("更新包超出大小限制。");
            }
            bytes.extend_from_slice(&chunk);
            let mut state = self.0.lock();
            if state.generation != id {
                return Err("已取消下载。");
            }
            state.status.total = total;
            state.status.downloaded = bytes.len() as u64;
            if start.elapsed() >= Duration::from_millis(250) {
                state.status.speed =
                    ((bytes.len() - previous) as f64 / start.elapsed().as_secs_f64()) as u64;
                previous = bytes.len();
                start = Instant::now();
            }
        }
        if !bytes.starts_with(b"MZ") || total.is_some_and(|n| n != bytes.len() as u64) {
            return Err("安装包格式或文件长度异常。");
        }
        update
            .verify(&bytes)
            .map_err(|_| "更新签名或版本验证失败，已丢弃安装包。")?;
        Ok(bytes)
    }
}

fn expected_asset(version: &str) -> String {
    format!("{RELEASES}/download/v{version}/LingKong-v{version}-windows-x64-setup.exe")
}
fn valid_asset(current: &str, version: &str, url: &str) -> bool {
    let (Ok(old), Ok(new)) = (
        semver::Version::parse(current),
        semver::Version::parse(version),
    ) else {
        return false;
    };
    new > old && new.pre.is_empty() && new.build.is_empty() && url == expected_asset(version)
}
async fn find_release(app: &AppHandle) -> Result<Option<Update>, &'static str> {
    let updater = app
        .updater_builder()
        .timeout(Duration::from_secs(25))
        .configure_client(|client| {
            client
                .https_only(true)
                .connect_timeout(Duration::from_secs(10))
        })
        .build()
        .map_err(|_| "更新服务配置无效。")?;
    let found = updater.check().await.map_err(|e| match e {
        tauri_plugin_updater::Error::ReleaseNotFound => {
            "未能取得 GitHub 正式版更新清单，请稍后再试。"
        }
        _ => "无法检查更新，请确认能访问 GitHub Releases 后重试。",
    })?;
    if let Some(ref item) = found {
        if !valid_asset(CURRENT, &item.version, item.download_url.as_str())
            || item.signature.trim().is_empty()
        {
            return Err("发布地址、版本或签名信息无效，已停止更新。");
        }
    }
    Ok(found)
}

pub fn schedule(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(8)).await;
        let service = app.state::<UpdateService>();
        loop {
            let automatic = {
                let s = service.0.lock();
                s.status.managed
                    && matches!(s.status.phase, Phase::Idle | Phase::Current | Phase::Error)
            };
            if automatic {
                let _ = service.check(app.clone(), true);
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
}

fn main_window(window: &WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("仅可从本机主窗口管理更新。".into());
    }
    Ok(())
}
#[tauri::command]
pub fn update_status(
    window: WebviewWindow,
    app: AppHandle,
    service: tauri::State<'_, UpdateService>,
) -> Result<UpdateStatus, String> {
    main_window(&window)?;
    Ok(service.snapshot(&app))
}
#[tauri::command]
pub fn update_check(
    window: WebviewWindow,
    app: AppHandle,
    service: tauri::State<'_, UpdateService>,
) -> Result<UpdateStatus, String> {
    main_window(&window)?;
    service.check(app.clone(), false)?;
    Ok(service.snapshot(&app))
}
#[tauri::command]
pub fn update_download(
    window: WebviewWindow,
    app: AppHandle,
    service: tauri::State<'_, UpdateService>,
) -> Result<UpdateStatus, String> {
    main_window(&window)?;
    service.download()?;
    Ok(service.snapshot(&app))
}
#[tauri::command]
pub fn update_cancel(
    window: WebviewWindow,
    app: AppHandle,
    service: tauri::State<'_, UpdateService>,
) -> Result<UpdateStatus, String> {
    main_window(&window)?;
    service.0.lock().cancel_download()?;
    Ok(service.snapshot(&app))
}
#[tauri::command]
pub async fn update_install(
    window: WebviewWindow,
    app: AppHandle,
    version: String,
    service: tauri::State<'_, UpdateService>,
) -> Result<UpdateStatus, String> {
    main_window(&window)?;
    if !window.is_visible().unwrap_or(false)
        || !window.is_focused().unwrap_or(false)
        || !is_managed()
    {
        return Err("请在前台的安装版主窗口确认更新。".into());
    }
    let ctx = app.try_state::<ServerCtx>().ok_or("服务尚未就绪。")?;
    let guard = ctx.begin_exclusive_change()?;
    let (update, bytes) = {
        let mut state = service.0.lock();
        if !state.status.can_install(&version) {
            return Err("已确认的版本发生变化，请重新检查。".into());
        }
        let update = state
            .candidate
            .clone()
            .filter(|v| v.version == version)
            .ok_or("没有可安装的版本。")?;
        let bytes = state.bytes.take().ok_or("缺少已验证的安装包。")?;
        state.status.phase = Phase::Installing;
        (update, bytes)
    };
    let runner = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        // On Windows the plugin exits this process only after successfully
        // launching the signed NSIS installer. On failure restore normal use.
        if update.install(bytes).is_err() {
            runner
                .0
                .lock()
                .fail("安装程序未能启动，当前版本已保留。请重新检查更新。");
        }
    });
    Ok(service.snapshot(&app))
}

#[cfg(test)]
mod tests;
