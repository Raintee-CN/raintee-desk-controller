use chrono::{DateTime, Local};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::config::{
    PersistedSettings, default_device_name, generate_device_id, generate_remote_token,
    generate_temp_pin, load_settings, save_settings,
};
use crate::dpi::CaptureTransform;
use crate::recorder::FlightRecorder;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeoverMode {
    Idle,
    Controlling,
    Thinking,
    Yielded,
    Blocked,
}

impl TakeoverMode {
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Controlling => 1,
            Self::Thinking => 2,
            Self::Yielded => 3,
            Self::Blocked => 4,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Controlling,
            2 => Self::Thinking,
            3 => Self::Yielded,
            4 => Self::Blocked,
            _ => Self::Idle,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub active: bool,
    pub mode: TakeoverMode,
    pub session_id: String,
    pub status_text: String,
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub active_monitor: usize,
    pub action_count: u64,
    pub glow_intensity: f32,
    #[serde(default)]
    pub hud_full: bool,
    #[serde(default)]
    pub hud_keys: bool,
    #[serde(default = "default_hide_hud")]
    pub exclude_hud_from_capture: bool,
    pub human_yield_enabled: bool,
    pub privacy_shield_enabled: bool,
    pub flight_recorder_enabled: bool,
    pub remote_access_enabled: bool,
    pub remote_read_only: bool,
    pub device_name: String,
    pub device_id: String,
    pub temp_pin: String,
    pub relay_enabled: bool,
    pub relay_connected: bool,
    pub updated_at: DateTime<Local>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HudEvent {
    SessionChanged {
        snapshot: SessionSnapshot,
    },
    MonitorChanged {
        monitor_index: usize,
        origin_x: i32,
        origin_y: i32,
        width: u32,
        height: u32,
    },
    CursorMoved {
        x: i32,
        y: i32,
        smooth: bool,
    },
    MouseRipple {
        x: i32,
        y: i32,
        kind: String,
    },
    DragTether {
        active: bool,
        start_x: i32,
        start_y: i32,
        cur_x: i32,
        cur_y: i32,
    },
    KeystrokeToast {
        label: String,
    },
    ActionCaption {
        caption: String,
        action_count: u64,
    },
    GuardTriggered {
        reason: String,
        mode: TakeoverMode,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SomElement {
    pub tag_id: u32,
    pub role: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub center_x: i32,
    pub center_y: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyRule {
    pub id: String,
    pub pattern: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    pub glow_intensity: f32,
    #[serde(default)]
    pub hud_full: bool,
    #[serde(default)]
    pub hud_keys: bool,
    #[serde(default = "default_hide_hud")]
    pub exclude_hud_from_capture: bool,
    pub human_yield_enabled: bool,
    pub human_yield_threshold_px: f64,
    pub privacy_shield_enabled: bool,
    pub flight_recorder_enabled: bool,
    #[serde(default = "default_max_flights")]
    pub max_flight_sessions: usize,
    #[serde(default)]
    pub remote_access_enabled: bool,
    #[serde(default)]
    pub remote_read_only: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trusted_controller: String,
    #[serde(default = "generate_remote_token")]
    pub remote_token: String,
    #[serde(default = "default_device_name")]
    pub device_name: String,
    #[serde(default = "generate_device_id")]
    pub device_id: String,
    #[serde(default)]
    pub relay_enabled: bool,
    #[serde(default)]
    pub relay_url: String,
    // Old config files omit this flag. Only a fresh Desktop should prompt.
    #[serde(default)]
    pub relay_setup_pending: bool,
}

impl EngineConfig {
    pub fn needs_relay_setup(&self) -> bool {
        self.relay_setup_pending && !self.relay_enabled && self.relay_url.trim().is_empty()
    }
}

fn default_hide_hud() -> bool {
    true
}

fn default_max_flights() -> usize {
    50
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            glow_intensity: 0.88,
            hud_full: false,
            hud_keys: false,
            exclude_hud_from_capture: default_hide_hud(),
            human_yield_enabled: true,
            human_yield_threshold_px: 165.0,
            privacy_shield_enabled: true,
            flight_recorder_enabled: true,
            max_flight_sessions: 50,
            remote_access_enabled: false,
            remote_read_only: false,
            trusted_controller: String::new(),
            remote_token: generate_remote_token(),
            device_name: default_device_name(),
            device_id: generate_device_id(),
            relay_enabled: false,
            relay_url: String::new(),
            relay_setup_pending: true,
        }
    }
}

fn default_privacy_rules() -> Vec<PrivacyRule> {
    vec![
        PrivacyRule {
            id: "rule-1password".into(),
            pattern: "1Password".into(),
            enabled: true,
        },
        PrivacyRule {
            id: "rule-bitwarden".into(),
            pattern: "Bitwarden".into(),
            enabled: true,
        },
        PrivacyRule {
            id: "rule-keepass".into(),
            pattern: "KeePass".into(),
            enabled: true,
        },
        PrivacyRule {
            id: "rule-secret-cn".into(),
            pattern: "隐私密钥保险箱".into(),
            enabled: true,
        },
    ]
}

pub struct LingKongState {
    session: RwLock<SessionSnapshot>,
    pub config: RwLock<EngineConfig>,
    pub privacy_rules: RwLock<Vec<PrivacyRule>>,
    pub last_som_elements: RwLock<Vec<SomElement>>,
    pub last_capture_transform: RwLock<Option<CaptureTransform>>,
    pub events_tx: broadcast::Sender<HudEvent>,
    pub recorder: FlightRecorder,
    pub synthetic_busy: AtomicBool,
    pub input_epoch: tokio::sync::watch::Sender<u64>,
    // Lock-free atomics for zero-overhead Win32 low-level hook hot path
    active_atomic: AtomicBool,
    mode_atomic: AtomicU8,
    human_yield_atomic: AtomicBool,
    remote_share_atomic: AtomicBool,
    active_monitor: AtomicUsize,
    relay_connected: AtomicBool,
    temp_pin: RwLock<String>,
}

impl LingKongState {
    pub fn new(flights_dir: PathBuf) -> Self {
        let (events_tx, _) = broadcast::channel(512);
        let persisted = load_settings();
        let cfg = persisted
            .as_ref()
            .map(|p| p.config.clone())
            .unwrap_or_else(|| EngineConfig {
                // An unreadable file must not trigger a first-run overwrite.
                relay_setup_pending: matches!(
                    crate::config::settings_path().try_exists(),
                    Ok(false)
                ),
                ..EngineConfig::default()
            });
        let rules = persisted
            .map(|p| p.privacy_rules)
            .unwrap_or_else(default_privacy_rules);

        let (cx, cy) = crate::dpi::get_cursor_pos().unwrap_or((960, 540));
        let initial_pin = generate_temp_pin();

        let initial_session = SessionSnapshot {
            active: false,
            mode: TakeoverMode::Idle,
            session_id: Uuid::new_v4().to_string(),
            status_text: "待命 · 等待大模型 Agent 接管指令".to_string(),
            cursor_x: cx,
            cursor_y: cy,
            active_monitor: 0,
            action_count: 0,
            glow_intensity: cfg.glow_intensity,
            hud_full: cfg.hud_full,
            hud_keys: cfg.hud_keys,
            exclude_hud_from_capture: cfg.exclude_hud_from_capture,
            human_yield_enabled: cfg.human_yield_enabled,
            privacy_shield_enabled: cfg.privacy_shield_enabled,
            flight_recorder_enabled: cfg.flight_recorder_enabled,
            remote_access_enabled: cfg.remote_access_enabled,
            remote_read_only: cfg.remote_read_only,
            device_name: cfg.device_name.clone(),
            device_id: cfg.device_id.clone(),
            temp_pin: initial_pin.clone(),
            relay_enabled: cfg.relay_enabled,
            relay_connected: false,
            updated_at: Local::now(),
        };

        let yield_en = cfg.human_yield_enabled;
        let max_flights = cfg.max_flight_sessions;

        Self {
            session: RwLock::new(initial_session),
            config: RwLock::new(cfg),
            privacy_rules: RwLock::new(rules),
            last_som_elements: RwLock::new(Vec::new()),
            last_capture_transform: RwLock::new(None),
            events_tx,
            recorder: FlightRecorder::new(flights_dir, max_flights),
            synthetic_busy: AtomicBool::new(false),
            input_epoch: tokio::sync::watch::channel(0).0,
            active_atomic: AtomicBool::new(false),
            mode_atomic: AtomicU8::new(TakeoverMode::Idle.to_u8()),
            human_yield_atomic: AtomicBool::new(yield_en),
            remote_share_atomic: AtomicBool::new(false),
            active_monitor: AtomicUsize::new(0),
            relay_connected: AtomicBool::new(false),
            temp_pin: RwLock::new(initial_pin),
        }
    }

    pub fn temp_pin(&self) -> String {
        self.temp_pin.read().clone()
    }

    pub fn refresh_temp_pin(&self) -> String {
        let new_pin = generate_temp_pin();
        *self.temp_pin.write() = new_pin.clone();
        new_pin
    }

    /// Accepts either the active 6-digit temporary PIN or the persistent remote_token.
    pub fn verify_remote_secret(&self, secret: &str) -> bool {
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            return false;
        }
        if *self.temp_pin.read() == trimmed {
            return true;
        }
        self.config.read().remote_token == trimmed
    }

    pub fn set_relay_connected(&self, connected: bool) {
        self.relay_connected.store(connected, Ordering::Relaxed);
    }

    pub fn is_relay_connected(&self) -> bool {
        self.relay_connected.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn is_active_fast(&self) -> bool {
        self.active_atomic.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn mode_fast(&self) -> TakeoverMode {
        TakeoverMode::from_u8(self.mode_atomic.load(Ordering::Relaxed))
    }

    #[inline]
    pub fn is_human_yield_fast(&self) -> bool {
        self.human_yield_atomic.load(Ordering::Relaxed)
    }

    pub fn set_remote_share_active(&self, active: bool) {
        self.remote_share_atomic.store(active, Ordering::Relaxed);
    }

    #[inline]
    pub fn is_remote_share_fast(&self) -> bool {
        self.remote_share_atomic.load(Ordering::Relaxed)
    }

    pub fn active_monitor(&self) -> usize {
        self.active_monitor.load(Ordering::Relaxed)
    }

    pub fn set_active_monitor(&self, idx: usize) -> bool {
        let prev = self.active_monitor.swap(idx, Ordering::Relaxed);
        if prev != idx {
            self.session.write().active_monitor = idx;
            true
        } else {
            false
        }
    }

    /// Publish a settings edit only after the replacement file was saved.
    pub fn update_config(&self, edit: impl FnOnce(&mut EngineConfig)) -> anyhow::Result<()> {
        let mut current = self.config.write();
        if crate::config::settings_path().try_exists()? && load_settings().is_none() {
            anyhow::bail!("无法读取原有配置");
        }
        let mut next = current.clone();
        edit(&mut next);
        save_settings(&PersistedSettings {
            config: next.clone(),
            privacy_rules: self.privacy_rules.read().clone(),
        })?;
        self.human_yield_atomic
            .store(next.human_yield_enabled, Ordering::Relaxed);
        *current = next;
        Ok(())
    }

    pub fn persist_settings(&self) {
        let cfg = self.config.read();
        self.human_yield_atomic
            .store(cfg.human_yield_enabled, Ordering::Relaxed);
        let rules = self.privacy_rules.read().clone();
        let _ = save_settings(&PersistedSettings {
            config: cfg.clone(),
            privacy_rules: rules,
        });
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        let mut s = self.session.read().clone();
        if let Ok((cx, cy)) = crate::dpi::get_cursor_pos() {
            s.cursor_x = cx;
            s.cursor_y = cy;
        }
        let cfg = self.config.read();
        s.glow_intensity = cfg.glow_intensity;
        s.hud_full = cfg.hud_full;
        s.hud_keys = cfg.hud_keys;
        s.exclude_hud_from_capture = cfg.exclude_hud_from_capture;
        s.human_yield_enabled = cfg.human_yield_enabled;
        s.privacy_shield_enabled = cfg.privacy_shield_enabled;
        s.flight_recorder_enabled = cfg.flight_recorder_enabled;
        s.remote_access_enabled = cfg.remote_access_enabled;
        s.remote_read_only = cfg.remote_read_only;
        s.device_name = cfg.device_name.clone();
        s.device_id = cfg.device_id.clone();
        s.temp_pin = self.temp_pin.read().clone();
        s.relay_enabled = cfg.relay_enabled;
        s.relay_connected = self.relay_connected.load(Ordering::Relaxed);
        s.active_monitor = self.active_monitor.load(Ordering::Relaxed);
        s
    }

    pub fn set_session_mode(
        &self,
        active: bool,
        mode: TakeoverMode,
        status_text: Option<String>,
        new_session: bool,
    ) -> SessionSnapshot {
        self.active_atomic.store(active, Ordering::Release);
        self.mode_atomic.store(mode.to_u8(), Ordering::Release);

        let mut s = self.session.write();
        if new_session && (!s.active || s.mode == TakeoverMode::Idle) {
            s.session_id = Uuid::new_v4().to_string();
            s.action_count = 0;
            self.recorder.prune_old_sessions();
        }
        s.active = active;
        s.mode = mode;
        if let Some(txt) = status_text {
            s.status_text = txt;
        }
        if let Ok((cx, cy)) = crate::dpi::get_cursor_pos() {
            s.cursor_x = cx;
            s.cursor_y = cy;
        }
        let cfg = self.config.read();
        s.glow_intensity = cfg.glow_intensity;
        s.hud_full = cfg.hud_full;
        s.hud_keys = cfg.hud_keys;
        s.exclude_hud_from_capture = cfg.exclude_hud_from_capture;
        s.human_yield_enabled = cfg.human_yield_enabled;
        s.privacy_shield_enabled = cfg.privacy_shield_enabled;
        s.flight_recorder_enabled = cfg.flight_recorder_enabled;
        s.remote_access_enabled = cfg.remote_access_enabled;
        s.remote_read_only = cfg.remote_read_only;
        s.device_name = cfg.device_name.clone();
        s.device_id = cfg.device_id.clone();
        s.temp_pin = self.temp_pin.read().clone();
        s.relay_enabled = cfg.relay_enabled;
        s.relay_connected = self.relay_connected.load(Ordering::Relaxed);
        s.active_monitor = self.active_monitor.load(Ordering::Relaxed);
        s.updated_at = Local::now();
        let snap = s.clone();
        drop(cfg);
        drop(s);
        let _ = self.events_tx.send(HudEvent::SessionChanged {
            snapshot: snap.clone(),
        });
        snap
    }

    pub fn record_action_caption(&self, caption: impl Into<String>) -> u64 {
        let caption_str = caption.into();
        let count = {
            let mut s = self.session.write();
            s.action_count += 1;
            s.status_text = caption_str.clone();
            if let Ok((cx, cy)) = crate::dpi::get_cursor_pos() {
                s.cursor_x = cx;
                s.cursor_y = cy;
            }
            s.updated_at = Local::now();
            s.action_count
        };
        let _ = self.events_tx.send(HudEvent::ActionCaption {
            caption: caption_str,
            action_count: count,
        });
        count
    }

    pub fn ensure_controllable(&self, auto_start_label: &str) -> anyhow::Result<String> {
        let s = self.session.read().clone();
        if s.mode == TakeoverMode::Yielded {
            anyhow::bail!(
                "灵控接管已处于「人工礼让暂停 (Yielded)」状态：检测到用户手动移动了物理鼠标。请调用 cua_session_control(action='resume') 恢复，或在控制台解除暂停。"
            );
        }
        if s.mode == TakeoverMode::Blocked {
            anyhow::bail!(
                "灵控接管已被「安全熔断 (Blocked)」拦截：用户触发了紧急热键。请调用 cua_session_control(action='start') 重新开启会话。"
            );
        }
        if !s.active || s.mode == TakeoverMode::Idle || s.mode == TakeoverMode::Thinking {
            let snap = self.set_session_mode(
                true,
                TakeoverMode::Controlling,
                Some(auto_start_label.to_string()),
                !s.active,
            );
            return Ok(snap.session_id);
        }
        Ok(s.session_id)
    }

    pub fn cancel_inputs(&self) {
        self.input_epoch.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub fn trigger_guard(&self, mode: TakeoverMode, reason: impl Into<String>) {
        self.cancel_inputs();
        let reason_str = reason.into();
        let active = matches!(mode, TakeoverMode::Yielded | TakeoverMode::Blocked);
        let snap = self.set_session_mode(active, mode, Some(reason_str.clone()), false);
        let _ = self.events_tx.send(HudEvent::GuardTriggered {
            reason: reason_str.clone(),
            mode,
        });
        if self.config.read().flight_recorder_enabled {
            let _ = self.recorder.append_event(
                &snap.session_id,
                "guard_triggered",
                serde_json::json!({ "mode": mode, "reason": reason_str }),
                None,
            );
        }
    }

    pub fn set_synthetic_busy(&self, busy: bool) {
        self.synthetic_busy.store(busy, Ordering::SeqCst);
    }

    pub fn is_synthetic_busy(&self) -> bool {
        self.synthetic_busy.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::EngineConfig;

    #[test]
    fn new_and_legacy_configs_have_no_implicit_relay() {
        let config = EngineConfig::default();
        assert!(!config.relay_enabled);
        assert!(config.relay_url.is_empty());
        assert!(config.needs_relay_setup());
        let saved = serde_json::to_value(&config).unwrap();
        assert!(
            serde_json::from_value::<EngineConfig>(saved)
                .unwrap()
                .needs_relay_setup()
        );

        let mut legacy = serde_json::to_value(config).unwrap();
        let fields = legacy.as_object_mut().unwrap();
        fields.remove("relay_setup_pending");
        fields.remove("relay_enabled");
        fields.remove("relay_url");
        let restored: EngineConfig = serde_json::from_value(legacy).unwrap();
        assert!(!restored.relay_enabled);
        assert!(restored.relay_url.is_empty());
        assert!(!restored.needs_relay_setup());
    }

    #[test]
    fn old_desktops_start_with_static_hud_and_keep_preferences() {
        let mut old = serde_json::to_value(EngineConfig::default()).unwrap();
        for field in ["hud_full", "hud_keys", "exclude_hud_from_capture"] {
            old.as_object_mut().unwrap().remove(field);
        }
        let mut cfg: EngineConfig = serde_json::from_value(old).unwrap();
        assert!(!cfg.hud_full && !cfg.hud_keys && cfg.exclude_hud_from_capture);
        cfg.hud_full = true;
        cfg.hud_keys = true;
        cfg.exclude_hud_from_capture = false;
        let saved: EngineConfig =
            serde_json::from_value(serde_json::to_value(cfg).unwrap()).unwrap();
        assert!(saved.hud_full && saved.hud_keys && !saved.exclude_hud_from_capture);
    }

    #[test]
    fn configured_or_skipped_never_prompts() {
        let mut cfg = EngineConfig::default();
        cfg.relay_url = "https://relay.example.com".into();
        assert!(!cfg.needs_relay_setup());
        cfg.relay_url.clear();
        cfg.relay_enabled = true;
        assert!(!cfg.needs_relay_setup());
        cfg.relay_enabled = false;
        cfg.relay_setup_pending = false;
        assert!(!cfg.needs_relay_setup());
    }
}
