mod log;
mod relay;
mod streams;

use std::{env, io, net::SocketAddr};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> io::Result<()> {
    let (log_level, log_dir) = log::init();
    let host = env::var("LINGKONG_RELAY_HOST").unwrap_or_default();
    let host = match host.trim() {
        "" => "127.0.0.1",
        value => value,
    };
    let raw = env::var("LINGKONG_RELAY_PORT").unwrap_or_default();
    let port = match raw.trim() {
        "" => 8080,
        s => s.parse::<u16>().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid LINGKONG_RELAY_PORT")
        })?,
    };
    let socket = TcpListener::bind((host, port)).await?;
    let bound_port = socket.local_addr()?.port();
    // Test runners use an ephemeral listener and read this one line.
    println!(
        "lingkong-relay {} ready port={}",
        env!("CARGO_PKG_VERSION"),
        bound_port
    );
    log_info!(
        "server_start",
        "version={} host={} port={} log_level={} log_dir={}",
        env!("CARGO_PKG_VERSION"),
        log::sanitize(host),
        bound_port,
        log_level,
        log::sanitize(&log_dir)
    );
    let state = relay::Relay::default();
    axum::serve(
        socket,
        relay::app(state.clone()).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        #[cfg(unix)]
        let sig = {
            use tokio::signal::unix::{SignalKind, signal};
            let mut terminate = signal(SignalKind::terminate()).expect("SIGTERM");
            tokio::select! {
                _ = terminate.recv() => "SIGTERM",
                _ = tokio::signal::ctrl_c() => "SIGINT",
            }
        };
        #[cfg(not(unix))]
        let sig = {
            let _ = tokio::signal::ctrl_c().await;
            "SIGINT"
        };
        let (online, reqs, replies, timeouts) = state.summary();
        log_info!(
            "server_shutdown",
            "signal={} online_devices={} requests={} replies={} timeouts={}",
            sig,
            online,
            reqs,
            replies,
            timeouts
        );
        state.shutdown();
    })
    .await
}
