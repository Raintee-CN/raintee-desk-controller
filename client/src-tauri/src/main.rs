#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod relay_client;
mod server;
mod updates;
mod win_overlay;

use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{
    Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

use lingkong_core::{
    config::{DAEMON_PORT, generate_and_store_auth_token, read_auth_token},
    dpi::enable_per_monitor_dpi_v2,
    guard::start_hardware_guard,
    single_instance::acquire_single_instance,
    state::{LingKongState, TakeoverMode},
};

struct AuthTokenState(Arc<String>);

#[derive(Serialize)]
struct DaemonAuthInfo {
    base_url: String,
    token: String,
}

#[tauri::command]
fn get_daemon_auth(auth: State<'_, AuthTokenState>) -> DaemonAuthInfo {
    DaemonAuthInfo {
        base_url: format!("http://127.0.0.1:{}", DAEMON_PORT),
        token: auth.0.as_ref().clone(),
    }
}

fn resolve_flights_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            if anc.join("Cargo.toml").exists() && anc.join("crates").exists() {
                return anc.join("flights");
            }
        }
    }
    lingkong_core::config::app_data_dir().join("flights")
}

/// If another LingKong instance is already running, ask it to surface its main console window.
fn wake_existing_instance() {
    if let Some(token) = read_auth_token() {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_millis(800))
            .no_proxy()
            .build();
        if let Ok(c) = client {
            let _ = c
                .post(format!("http://127.0.0.1:{}/api/call", DAEMON_PORT))
                .bearer_auth(token)
                .json(&serde_json::json!({
                    "name": "cua_session_control",
                    "arguments": { "action": "show_console" }
                }))
                .send();
        }
    }
}

fn main() {
    if updates::installer_running() {
        return;
    }
    enable_per_monitor_dpi_v2();

    let start_background = std::env::args().any(|a| a == "--background" || a == "--minimized");

    // Enforce Single-Instance Guard: double-clicking lingkong.exe wakes existing console cleanly
    let _single_instance_guard = match acquire_single_instance() {
        Some(g) => g,
        None => {
            if !start_background {
                wake_existing_instance();
            }
            return;
        }
    };

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let auth_token = Arc::new(generate_and_store_auth_token());
    let state = Arc::new(LingKongState::new(resolve_flights_dir()));
    start_hardware_guard(state.clone());

    let state_for_setup = state.clone();
    let token_for_setup = auth_token.clone();

    use server::relay_setup::relay_setup;
    use server::share::{share_decide, share_notice};
    use server::ssh::ssh_control;
    use updates::{update_cancel, update_check, update_download, update_install, update_status};
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::UpdateService::new())
        .manage(AuthTokenState(auth_token))
        .invoke_handler(tauri::generate_handler![
            get_daemon_auth,
            relay_setup,
            ssh_control,
            share_notice,
            share_decide,
            update_status,
            update_check,
            update_download,
            update_cancel,
            update_install
        ])
        .setup(move |app| {
            let handle = app.handle().clone();

            if let Some(main_win) = app.get_webview_window("main") {
                let _ = win_overlay::set_overlay_capture_visibility(&main_win, true);
                if !start_background {
                    let _ = main_win.show();
                }
                let main_clone = main_win.clone();
                main_win.on_window_event(move |ev| {
                    if let tauri::WindowEvent::Focused(true) = ev {
                        let _ = main_clone.emit_to("main", "viewer-visible", ());
                    }
                    if let tauri::WindowEvent::CloseRequested { api, .. } = ev {
                        api.prevent_close();
                        if let Some(ctx) = main_clone.try_state::<server::ServerCtx>() {
                            ctx.ssh.end(true);
                        }
                        let _ = main_clone.emit_to("main", "ssh-closed", ());
                        let _ = main_clone.emit_to("main", "viewer-closed", ());
                        let _ = main_clone.hide();
                    }
                });
            }

            let overlay_win = WebviewWindowBuilder::new(
                app,
                "overlay",
                WebviewUrl::App("index.html?view=overlay".into()),
            )
            .title("LingKong Overlay")
            .transparent(true)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .shadow(false)
            .focused(false)
            .visible(true)
            .build()?;

            let exclude = state_for_setup.config.read().exclude_hud_from_capture;
            let _ = win_overlay::configure_overlay_window(&overlay_win, exclude);

            let notice = WebviewWindowBuilder::new(
                app,
                server::share::NOTICE,
                WebviewUrl::App("index.html?view=share".into()),
            )
            .title("灵控 · 桌面共享")
            .inner_size(server::share::NOTICE_WIDTH, server::share::NOTICE_HEIGHT)
            .resizable(false)
            .minimizable(true)
            .maximizable(false)
            .always_on_top(true)
            .focused(false)
            .visible(false)
            .build()?;
            let _ = win_overlay::set_overlay_capture_visibility(&notice, true);
            // Anchor only at startup. Dragging the title bar sets the user's
            // preferred position for subsequent shares in this process.
            if let (Ok(Some(m)), Ok(size)) = (notice.primary_monitor(), notice.outer_size()) {
                let area = m.work_area();
                let inset = (16.0 * m.scale_factor()).round() as i32;
                let x = area.position.x
                    + (area.size.width as i32 - size.width as i32 - inset).max(0);
                let y = area.position.y + inset;
                let _ = notice.set_position(tauri::PhysicalPosition::new(x, y));
            }
            let notice_app = handle.clone();
            notice.on_window_event(move |ev| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = ev {
                    api.prevent_close();
                    if let Some(ctx) = notice_app.try_state::<server::ServerCtx>() {
                        server::share::end(&ctx, "已关闭桌面共享");
                    }
                }
            });

            let show_item = MenuItem::with_id(
                app,
                "show_console",
                "打开 LingKong 灵控中枢",
                true,
                None::<&str>,
            )?;
            let stop_item = MenuItem::with_id(
                app,
                "stop_takeover",
                "立即停止共享与接管",
                true,
                None::<&str>,
            )?;
            let quit_item =
                MenuItem::with_id(app, "quit_app", "退出 LingKong 灵控", true, None::<&str>)?;
            let tray_menu = Menu::with_items(app, &[&show_item, &stop_item, &quit_item])?;

            let st_tray = state_for_setup.clone();
            let icon = app.default_window_icon().cloned().unwrap();
            let _tray = TrayIconBuilder::new()
                .icon(icon)
                .tooltip("LingKong 灵控 · AI 桌面接管引擎")
                .menu(&tray_menu)
                .on_menu_event(move |app_h, event| match event.id.as_ref() {
                    "show_console" => {
                        if let Some(w) = app_h.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.unminimize();
                            let _ = w.set_focus();
                        }
                    }
                    "stop_takeover" => {
                        if let Some(ctx) = app_h.try_state::<server::ServerCtx>() {
                            ctx.ssh.end(false);
                            server::share::end(&ctx, "已从托盘终止桌面共享");
                        }
                        st_tray.cancel_inputs();
                        st_tray.set_session_mode(
                            false,
                            TakeoverMode::Idle,
                            Some("⏹ 已从系统托盘手动结束接管".into()),
                            false,
                        );
                    }
                    "quit_app" => {
                        if let Some(ctx) = app_h.try_state::<server::ServerCtx>() {
                            ctx.ssh.end(true);
                        }
                        app_h.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, ev| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        if let Some(w) = tray.app_handle().get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.unminimize();
                            let _ = w.set_focus();
                        }
                    }
                })
                .build(app)?;

            let mut rx = state_for_setup.events_tx.subscribe();
            let emitter_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    let ev = match rx.recv().await {
                        Ok(ev) => ev,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    };
                    if matches!(
                        ev,
                        lingkong_core::state::HudEvent::GuardTriggered {
                            mode: TakeoverMode::Blocked,
                            ..
                        }
                    ) {
                        if let Some(ctx) = emitter_handle.try_state::<server::ServerCtx>() {
                            ctx.ssh.end(false);
                            server::share::end(&ctx, "本机用户已中止共享");
                        }
                    }
                    let _ = emitter_handle.emit("hud-event", &ev);
                }
            });

            relay_client::spawn_relay_tunnel_worker(state_for_setup.clone());

            server::spawn_http_daemon(
                state_for_setup.clone(),
                handle,
                token_for_setup,
                DAEMON_PORT,
            );
            updates::schedule(app.handle().clone());

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running LingKong application");
}
