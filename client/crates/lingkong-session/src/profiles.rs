//! Independent of devices.json. Never serialize a passphrase or relay token.
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
use std::path::Prefix;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Component, Path},
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Relay {
    pub address: String,
    pub agent: String,
    #[serde(default)]
    pub ca_path: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_path: String,
    pub fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) relay: Option<Relay>,
}

fn field(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s == s.trim()
        && s.chars().count() <= max
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn local_path(s: &str) -> bool {
    let path = Path::new(s);
    if !field(s, 1024)
        || !path.is_absolute()
        || path.file_name().is_none()
        || path.components().any(|p| p == Component::ParentDir)
    {
        return false;
    }
    #[cfg(windows)]
    {
        // UNC shares, device paths and alternate streams are not key locations.
        matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
            && !s[2..].contains(':')
    }
    #[cfg(not(windows))]
    {
        // No shell expansion or reliance on the helper's environment.
        !s.starts_with("//")
    }
}
fn hostname(s: &str) -> bool {
    s.parse::<std::net::IpAddr>().is_ok()
        || (s.len() <= 253
            && s.split('.').all(|part| {
                !part.is_empty()
                    && part.len() <= 63
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            }))
}
impl Profile {
    pub(super) fn validate(&self) -> Result<(), &'static str> {
        if !field(&self.name, 48) || !field(&self.user, 64) || self.user.contains('@') {
            return Err("请检查连接名称和 SSH 用户名。");
        }
        if !hostname(&self.host) || self.port == 0 {
            return Err("请填写有效的主机名或 IP，并单独填写端口。");
        }
        if !local_path(&self.key_path) {
            return Err("请填写主控机本地私钥文件的绝对路径。");
        }
        if !self.fingerprint.strip_prefix("SHA256:").is_some_and(|fp| {
            fp.len() == 43 && STANDARD_NO_PAD.decode(fp).is_ok_and(|v| v.len() == 32)
        }) {
            return Err("需要从可信渠道核对目标主机的 SHA256 指纹。");
        }
        if let Some(ref relay) = self.relay {
            let valid = relay.address.rsplit_once(':').is_some_and(|(addr, port)| {
                let host = addr
                    .strip_prefix('[')
                    .and_then(|v| v.strip_suffix(']'))
                    .unwrap_or(addr);
                hostname(host)
                    && (!host.contains(':') || addr.starts_with('['))
                    && port.parse::<u16>().is_ok_and(|v| v > 0)
            });
            if !valid
                || !field(&relay.agent, 128)
                || (!relay.ca_path.is_empty() && !local_path(&relay.ca_path))
            {
                return Err("请核对 SSH 中继地址、节点 ID 和本地 CA 文件位置。");
            }
        }
        Ok(())
    }
}

const BAD: &str = "SSH 连接列表无法读取，已停止写入以保护原文件。";
const WRITE: &str = "保存 SSH 连接列表失败，原文件未更改。";

pub(super) fn read(path: &Path) -> Result<Vec<Profile>, &'static str> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(BAD),
    };
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return Err(BAD);
    }
    #[cfg(unix)]
    if meta.permissions().mode() & 0o077 != 0 {
        return Err("SSH 连接列表权限过宽。请将 ssh-profiles.json 的权限设为 600。");
    }
    let profiles: Vec<Profile> =
        serde_json::from_slice(&fs::read(path).map_err(|_| BAD)?).map_err(|_| BAD)?;
    let mut ids = std::collections::HashSet::new();
    for p in &profiles {
        if Uuid::parse_str(&p.id).is_err() || !ids.insert(&p.id) || p.validate().is_err() {
            return Err(BAD);
        }
    }
    Ok(profiles)
}

pub(super) fn write(path: &Path, profiles: &[Profile]) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec_pretty(profiles).map_err(|_| WRITE)?;
    if bytes.len() > 1024 * 1024 {
        return Err("连接列表超过大小限制。");
    }
    let mut dir = fs::DirBuilder::new();
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        dir.mode(0o700);
        options.mode(0o600);
    }
    dir.recursive(true)
        .create(path.parent().ok_or(WRITE)?)
        .map_err(|_| WRITE)?;
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut file = options
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|_| WRITE)?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    if result.and_then(|_| fs::rename(&temp, path)).is_err() {
        let _ = fs::remove_file(&temp);
        return Err(WRITE);
    }
    Ok(())
}
