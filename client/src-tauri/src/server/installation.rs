//! Installation and relay setup are exclusive with both ends of a control session. Checks and
//! downloads do not take this guard and remain available during a session.
use super::share::Host;
use axum::{
    Json,
    extract::{Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::{OwnedMutexGuard, OwnedRwLockWriteGuard, RwLock};

const BUSY: &str = "请先结束桌面操作、共享或 SSH 会话，并离开 SSH 工作台后重试。";

/// Retain all locks until process exit. Dropping on any failed install allows
/// requests and tray actions again, without a separate state reset.
#[must_use]
pub struct InstallGuard {
    _operation: OwnedMutexGuard<()>,
    _capture: OwnedMutexGuard<()>,
    _mutations: OwnedRwLockWriteGuard<()>,
}

impl InstallGuard {
    pub(super) fn acquire(
        mutations: &Arc<RwLock<()>>,
        host: &Host,
        control_active: impl FnOnce() -> bool,
    ) -> Result<Self, &'static str> {
        // Never queue installation. A queued update could otherwise start
        // after a user had switched to a different session.
        let guard = Self {
            _mutations: mutations.clone().try_write_owned().map_err(|_| BUSY)?,
            // Native consent and blocking captures can outlive HTTP handlers.
            _operation: host.operation.clone().try_lock_owned().map_err(|_| BUSY)?,
            _capture: host.capture.clone().try_lock_owned().map_err(|_| BUSY)?,
        };
        // Recheck only after ruling out concurrent starts.
        if host.session.try_lock().is_none_or(|s| s.is_some()) || control_active() {
            return Err(BUSY);
        }
        Ok(guard)
    }
}

/// Run after authentication. Keep health and other read-only endpoints available.
pub(super) async fn permit_request(
    State(mutations): State<Arc<RwLock<()>>>,
    req: Request,
    next: Next,
) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(req).await;
    }
    let Ok(_guard) = mutations.try_read() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ok":false,"error":"客户端正在更新或保存中继设置，请稍后重试。"})),
        )
            .into_response();
    };
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::share::Session;
    use uuid::Uuid;

    #[test]
    fn pending_host_and_live_viewer_or_local_ai_prevent_installation() {
        let host = Host::default();
        let requests = Arc::default();
        *host.session.lock() = Some(Session::new(Uuid::new_v4(), "test".into(), true));
        assert!(InstallGuard::acquire(&requests, &host, || false).is_err());
        *host.session.lock() = None;
        assert!(InstallGuard::acquire(&requests, &host, || true).is_err());
        assert!(InstallGuard::acquire(&requests, &host, || false).is_ok());
    }

    #[test]
    fn busy_http_tray_or_capture_refuses_without_queueing() {
        let host = Host::default();
        let requests: Arc<RwLock<()>> = Arc::default();
        let start = || InstallGuard::acquire(&requests, &host, || false);
        let request = requests.try_read().unwrap();
        assert!(start().is_err());
        drop(request);
        let operation = host.operation.try_lock().unwrap();
        assert!(start().is_err());
        drop(operation);
        let capture = host.capture.try_lock().unwrap();
        assert!(start().is_err());
        drop(capture);
        assert!(start().is_ok());
    }

    #[test]
    fn installation_and_failed_install_cleanup_are_mutually_exclusive_with_control() {
        let host = Host::default();
        let requests = Arc::default();
        let guard = InstallGuard::acquire(&requests, &host, || {
            assert!(requests.try_read().is_err());
            assert!(host.operation.try_lock().is_err());
            false
        })
        .unwrap();
        assert!(requests.try_read().is_err());
        assert!(host.operation.try_lock().is_err());
        assert!(host.capture.try_lock().is_err());
        assert!(InstallGuard::acquire(&requests, &host, || false).is_err());
        drop(guard);
        assert!(requests.try_read().is_ok());
        assert!(host.operation.try_lock().is_ok());
        assert!(host.capture.try_lock().is_ok());
    }
}
