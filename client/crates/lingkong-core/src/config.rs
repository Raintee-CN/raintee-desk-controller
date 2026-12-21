use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::UdpSocket;
use std::path::PathBuf;
use uuid::Uuid;

use crate::state::{EngineConfig, PrivacyRule};

pub const DAEMON_PORT: u16 = 19828;
pub const SYNTHETIC_EXTRA_INFO: usize = 0x4C4B4355; // 'LKCU'

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedSettings {
    pub config: EngineConfig,
    pub privacy_rules: Vec<PrivacyRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
    pub url: String,
    pub token: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceRoster {
    #[serde(default = "default_local_device")]
    pub active_device_id: String,
    #[serde(default)]
    pub devices: Vec<RemoteDevice>,
}

fn default_local_device() -> String {
    "local".to_string()
}

impl Default for DeviceRoster {
    fn default() -> Self {
        Self {
            active_device_id: default_local_device(),
            devices: Vec::new(),
        }
    }
}

pub fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Windows-PC".to_string())
}

pub fn generate_secret_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub fn generate_remote_token() -> String {
    format!("lk_rmt_{}", Uuid::new_v4().simple())
}

pub fn generate_device_id() -> String {
    let raw = Uuid::new_v4().as_u128();
    let p1 = (raw % 900) + 100;
    let p2 = ((raw / 1000) % 900) + 100;
    format!("LK-{}-{}", p1, p2)
}

/// Generates a 6-digit temporary numeric verification PIN (100000..=999999).
pub fn generate_temp_pin() -> String {
    let raw = Uuid::new_v4().as_u128();
    let num = (raw % 900_000) + 100_000;
    format!("{:06}", num)
}

/// Normalizes a six-digit code to the LK-XXX-XXX display format.
pub fn normalize_device_code(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let digits = clean.strip_prefix("LK").unwrap_or(&clean);
    if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_digit()) {
        format!("LK-{}-{}", &digits[..3], &digits[3..])
    } else if clean.starts_with("LK") && !raw.contains('-') && digits.len() >= 4 {
        format!("LK-{}", digits)
    } else {
        raw.trim().to_uppercase()
    }
}

pub fn build_relay_device_url(relay_url: &str, device_code: &str) -> String {
    let base = relay_url.trim().trim_end_matches('/');
    let code = normalize_device_code(device_code);
    format!("{}/relay/{}", base, code)
}

pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("LingKong");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn devices_path() -> PathBuf {
    app_data_dir().join("devices.json")
}

pub fn auth_token_path() -> PathBuf {
    app_data_dir().join("auth.token")
}

pub fn load_settings() -> Option<PersistedSettings> {
    let raw = fs::read_to_string(settings_path()).ok()?;
    serde_json::from_str::<PersistedSettings>(&raw).ok()
}

pub fn save_settings(settings: &PersistedSettings) -> Result<()> {
    let path = settings_path();
    let json = serde_json::to_string_pretty(settings)?;
    // Stage beside the target so a failed save leaves the previous file intact.
    let tmp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    if let Err(err) = fs::write(&tmp, json).and_then(|_| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(tmp);
        return Err(err.into());
    }
    Ok(())
}

pub fn load_device_roster() -> DeviceRoster {
    fs::read_to_string(devices_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<DeviceRoster>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_device_roster(roster: &DeviceRoster) -> Result<()> {
    let json = serde_json::to_string_pretty(roster)?;
    fs::write(devices_path(), json)?;
    Ok(())
}

/// Parses a 1-click pairing string: `lingkong://<url>|<token>|<name>`
pub fn parse_pair_string(pair: &str) -> Result<(String, String, String)> {
    let trimmed = pair.trim();
    let body = trimmed.strip_prefix("lingkong://").unwrap_or(trimmed);
    let parts: Vec<&str> = body.split('|').collect();
    if parts.len() < 2 {
        anyhow::bail!("配对串格式无效，应为 lingkong://http://<IP>:19828|<远程密钥>|<设备名>");
    }
    let url = parts[0].trim().trim_end_matches('/').to_string();
    let token = parts[1].trim().to_string();
    let name = parts
        .get(2)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| url.clone());
    if !url.starts_with("http://") && !url.starts_with("https://") {
        anyhow::bail!("设备地址必须以 http:// 或 https:// 开头");
    }
    if token.is_empty() {
        anyhow::bail!("远程密钥不能为空");
    }
    Ok((url, token, name))
}

/// Generates a fresh per-boot 256-bit local Bearer Token and writes it to %LOCALAPPDATA%\LingKong\auth.token
pub fn generate_and_store_auth_token() -> String {
    let token = generate_secret_token();
    let _ = fs::write(auth_token_path(), &token);
    token
}

pub fn read_auth_token() -> Option<String> {
    fs::read_to_string(auth_token_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Detects the machine's primary LAN / Tailscale IPv4 address for easy pairing string generation.
pub fn detect_lan_ipv4() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if !ip.starts_with("127.") && ip != "0.0.0.0" {
                    return ip;
                }
            }
        }
    }
    "127.0.0.1".to_string()
}
