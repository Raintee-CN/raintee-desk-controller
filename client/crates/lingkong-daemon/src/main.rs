//! Standalone, loopback-only SSH console. The browser and stdio clients
//! have distinct credentials and disjoint capabilities.
mod auth;
mod display;

use anyhow::{Context, Result, bail, ensure};
use auth::{Browser, TokenFile};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use lingkong_session::{AiRequest, Request as Control, Service};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Write},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::Mutex as Lease};

include!(concat!(env!("OUT_DIR"), "/web.rs"));

const HOST: &str = "127.0.0.1:19829";
const ORIGIN: &str = "http://127.0.0.1:19829";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' ws://127.0.0.1:19829; frame-ancestors 'none'; base-uri 'none'; form-action 'none'; object-src 'none'";

struct Console {
    local: TokenFile,
    browser: Mutex<Browser>,
    ssh: Service,
    display: display::Display,
    gate: Arc<Lease<()>>,
}
type Shared = Arc<Console>;

impl Console {
    fn reset(&self, b: &mut Browser) {
        self.display.close();
        self.ssh.end(true);
        let code = b.reset();
        // This is the only location where an interactive pairing secret
        // leaves the process. A fragment is not sent in the HTTP request.
        let _ = writeln!(
            io::stdout().lock(),
            "请在本机打开以下链接，10 分钟内有效，仅可使用一次。\n{ORIGIN}/#pair={code}"
        );
    }
    fn check(&self, b: &mut Browser) {
        self.display.expire();
        if b.seen.elapsed() >= auth::PAUSE {
            self.display.close();
        }
        if b.needs_code() {
            self.reset(b);
        } else if b.seen.elapsed() >= auth::DISCONNECT {
            if self.ssh.is_active() {
                self.ssh.end(true);
            }
            b.foreground = false;
        } else if b.seen.elapsed() >= auth::PAUSE {
            self.ssh.pause_ai();
        }
    }
}

fn info(app: &Console) -> Value {
    json!({"version": VERSION, "platform":std::env::consts::OS,
        "capabilities":{"ssh":true,"desktop":app.display.enabled || cfg!(target_os="linux"),"vnc":app.display.enabled}})
}
fn error(status: StatusCode, message: impl AsRef<str>) -> Response {
    (status, Json(json!({"error":message.as_ref()}))).into_response()
}
fn unique<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut all = headers.get_all(key).iter();
    let val = all.next()?.to_str().ok()?;
    all.next().is_none().then_some(val)
}
fn bearer(headers: &HeaderMap) -> &str {
    unique(headers, "authorization")
        .and_then(|s| s.strip_prefix("Bearer "))
        .unwrap_or("")
}
fn permitted(h: &HeaderMap, method: &Method, path: &str) -> bool {
    if unique(h, "host") != Some(HOST) {
        return false;
    }
    if h.contains_key("origin") && unique(h, "origin") != Some(ORIGIN) {
        return false;
    }
    if method == Method::GET || method == Method::HEAD {
        return true;
    }
    if method != Method::POST
        || !unique(h, "content-type").is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
    {
        return false;
    }
    if path == "/api/ssh/ai" {
        !h.contains_key("origin") && !h.contains_key("sec-fetch-site")
    } else {
        unique(h, "origin") == Some(ORIGIN)
            && (!h.contains_key("sec-fetch-site")
                || unique(h, "sec-fetch-site") == Some("same-origin"))
    }
}
async fn guard(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let mut res = if permitted(req.headers(), req.method(), path) && req.uri().query().is_none() {
        let limit = if path == "/api/ssh/ai" { 35 } else { 8 };
        tokio::time::timeout(Duration::from_secs(limit), next.run(req))
            .await
            .unwrap_or_else(|_| error(StatusCode::REQUEST_TIMEOUT, "请求超时。"))
    } else {
        error(StatusCode::FORBIDDEN, "仅允许本机同源请求。")
    };
    let headers = res.headers_mut();
    for (header, value) in [
        ("content-security-policy", CSP),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
        ("cache-control", "no-store"),
        ("x-frame-options", "DENY"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), display-capture=(self)",
        ),
    ] {
        headers.insert(header, HeaderValue::from_static(value));
    }
    res
}
async fn files(uri: Uri) -> Response {
    match asset(uri.path()) {
        Some((mime, data)) => ([(header::CONTENT_TYPE, mime)], data).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
async fn ping() -> Json<Value> {
    Json(json!({"service":"lingkong","status":"ok","version":VERSION,"ssh_ai":true,"mode":"web"}))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    code: String,
}
fn invalid() -> Response {
    error(StatusCode::BAD_REQUEST, "无效请求。")
}
fn unauthorized() -> Response {
    error(StatusCode::UNAUTHORIZED, "本机授权已失效。")
}
async fn pair(State(app): State<Shared>, payload: Result<Json<Pair>, JsonRejection>) -> Response {
    let Ok(Json(pair)) = payload else {
        return invalid();
    };
    let mut b = app.browser.lock();
    let Some(token) = b.pair(&pair.code.to_ascii_lowercase()) else {
        return error(
            StatusCode::UNAUTHORIZED,
            "配对码无效、过期或已使用。请检查终端中的链接，频繁尝试后请等待 30 秒。",
        );
    };
    let mut out = info(&app);
    out["token"] = json!(token);
    Json(out).into_response()
}

async fn web(
    State(app): State<Shared>,
    uri: Uri,
    h: HeaderMap,
    payload: Result<Json<Value>, JsonRejection>,
) -> Response {
    let mut b = app.browser.lock();
    app.check(&mut b);
    if !b.valid(bearer(&h)) {
        return unauthorized();
    }
    let Ok(Json(body)) = payload else {
        return invalid();
    };
    if !body.is_object() {
        return invalid();
    }
    match uri.path() {
        "/api/web/logout" => {
            app.reset(&mut b);
            StatusCode::NO_CONTENT.into_response()
        }
        "/api/web/info" => {
            if !b.foreground && !app.ssh.is_active() {
                b.seen = Instant::now();
            }
            Json(info(&app)).into_response()
        }
        "/api/web/desktop" => app.display.action(&app, &mut b, body),
        "/api/web/control" => {
            let Ok(req) = serde_json::from_value::<Control>(body) else {
                return invalid();
            };
            let protect = req.op == "protect";
            let release = req.op == "release";
            if protect {
                app.display.close();
            }
            if req.needs_focus() && !b.foreground {
                return error(StatusCode::CONFLICT, "请重新打开 SSH 工作台后操作。");
            }
            match app.ssh.control(req, || {
                app.gate
                    .clone()
                    .try_lock_owned()
                    .map_err(|_| lingkong_session::BUSY)
            }) {
                Ok(snapshot) => {
                    if protect || release {
                        b.foreground = protect;
                    }
                    if b.foreground || release {
                        b.seen = Instant::now();
                    }
                    Json(snapshot).into_response()
                }
                Err(msg) => error(StatusCode::CONFLICT, msg),
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn ai(
    State(app): State<Shared>,
    h: HeaderMap,
    payload: Result<Json<AiRequest>, JsonRejection>,
) -> Response {
    if !auth::matches(bearer(&h), &app.local.value) {
        return unauthorized();
    }
    let Ok(Json(req)) = payload else {
        return invalid();
    };
    app.check(&mut app.browser.lock());
    Json(app.ssh.request(req).await).into_response()
}
fn routes(app: Shared) -> Router {
    Router::new()
        .route("/api/ping", get(ping))
        .route("/api/ssh/ai", post(ai))
        .route("/api/web/pair", post(pair))
        .route("/api/web/info", post(web))
        .route("/api/web/control", post(web))
        .route("/api/web/desktop", post(web))
        .route("/api/web/display", get(display::connect))
        .route("/api/web/logout", post(web))
        .fallback(get(files))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(middleware::from_fn(guard))
        .with_state(app)
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! { _=tokio::signal::ctrl_c()=>(), _=term.recv()=>() }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let vnc = args.iter().any(|arg| arg == "--vnc");
    let args: Vec<_> = args.into_iter().filter(|a| a != "--vnc").collect();
    match args.as_slice() {
        [flag] if flag == "--version" || flag == "-V" => {
            println!("lingkongd {VERSION}");
            return Ok(());
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "lingkongd {VERSION}\n在本机 {ORIGIN} 启动 Web 工作台。Ctrl+C 退出。\n  --vnc   允许人工连接本机已有的 VNC 服务，仅限 127.0.0.1:5900。\n  --print-pairing-link   允许向重定向的标准输出写入私密配对链接，仅限受信任的终端。"
            );
            return Ok(());
        }
        [] => ensure!(
            io::stdout().is_terminal(),
            "请从本机交互终端运行，避免把配对码写入日志。"
        ),
        [flag] if flag == "--print-pairing-link" => (),
        _ => bail!("参数无效。请运行 lingkongd --help。"),
    }
    ensure!(
        asset("/").is_some(),
        "缺少 Web 工作台。请先在 client 运行 pnpm run build:web，再编译 lingkongd。"
    );
    let listener = TcpListener::bind(HOST)
        .await
        .context("本机端口 19829 不可用，请检查是否已启动灵控 Web。")?;
    let dir = lingkong_mcp::data_dir()?;
    let app = Arc::new(Console {
        local: TokenFile::create(&dir)?,
        browser: Mutex::new(Browser::new()),
        ssh: Service::new(dir),
        display: display::Display::new(vnc),
        gate: Arc::default(),
    });
    println!("灵控 Web v{VERSION} · 仅本机访问 · Ctrl+C 退出");
    app.reset(&mut app.browser.lock());
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        println!("链接丢失时，在此输入 reset 并回车，可结束当前会话并重新配对。");
        let owner = Arc::downgrade(&app);
        std::thread::spawn(move || {
            for line in io::stdin().lines() {
                let Ok(line) = line else { break };
                if line.trim() == "reset" {
                    let Some(owner) = owner.upgrade() else { break };
                    owner.reset(&mut owner.browser.lock());
                }
            }
        });
    }
    let watch = app.clone();
    let timer = tokio::spawn(async move {
        let mut ticks = tokio::time::interval(Duration::from_secs(1));
        loop {
            ticks.tick().await;
            watch.check(&mut watch.browser.lock());
        }
    });
    let result = tokio::select! {
        outcome = axum::serve(listener,routes(app.clone())).into_future()=>outcome,
        _ = shutdown()=>Ok(()),
    };
    app.display.close();
    timer.abort();
    let _ = timer.await;
    app.ssh.end(true);
    result?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watchdog_releases_lease_and_display_ticket() {
        let dir = std::env::temp_dir().join(auth::secret());
        let app = Console {
            local: TokenFile::create(&dir).unwrap(),
            browser: Mutex::new(Browser::new()),
            ssh: Service::new(dir.clone()),
            display: display::Display::new(true),
            gate: Arc::default(),
        };
        let mut b = app.browser.lock();
        let code = b.reset().to_owned();
        let t = b.pair(&code).unwrap();
        assert!(b.valid(&t));
        app.ssh
            .control(
                serde_json::from_value(json!({"op":"protect"})).unwrap(),
                || app.gate.clone().try_lock_owned().map_err(|_| "busy"),
            )
            .unwrap();
        b.foreground = true;
        assert_eq!(
            app.display
                .action(&app, &mut b, json!({"op":"open"}))
                .status(),
            StatusCode::CONFLICT
        );
        b.seen -= auth::DISCONNECT;
        app.check(&mut b);
        assert!(!app.ssh.is_active() && !b.foreground && b.valid(&t));
        assert_eq!(
            app.display
                .action(&app, &mut b, json!({"op":"open","host":"outside"}))
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            app.display
                .action(&app, &mut b, json!({"op":"open"}))
                .status(),
            StatusCode::OK
        );
        assert!(app.gate.try_lock().is_err());
        b.seen -= auth::PAUSE;
        app.check(&mut b);
        assert!(app.gate.try_lock().is_ok());
        drop(b);
        drop(app);
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn reject_foreign_browser_dns_rebinding_and_duplicate_auth() {
        let mut h = HeaderMap::new();
        h.insert("host", HeaderValue::from_static(HOST));
        h.insert("content-type", HeaderValue::from_static("application/json"));
        let web = |h: &HeaderMap| permitted(h, &Method::POST, "/api/web/control");
        let mcp = |h: &HeaderMap| permitted(h, &Method::POST, "/api/ssh/ai");
        assert!(mcp(&h) && !web(&h));
        h.insert("origin", HeaderValue::from_static(ORIGIN));
        assert!(!mcp(&h) && web(&h));
        h.insert("origin", HeaderValue::from_static("null"));
        assert!(!mcp(&h) && !web(&h));
        h.insert("origin", HeaderValue::from_static(ORIGIN));
        h.insert("host", HeaderValue::from_static("example.org"));
        assert!(!web(&h) && !permitted(&h, &Method::GET, "/"));
        h.append("authorization", HeaderValue::from_static("Bearer one"));
        h.append("authorization", HeaderValue::from_static("Bearer two"));
        assert_eq!(bearer(&h), "");
    }
}
