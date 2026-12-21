//! Local-only adapter shared by the standalone service, MCP and CLI.
use anyhow::{Context, Result, ensure};
use std::ffi::OsString;
use std::path::{Component, PathBuf};

pub mod ssh;

/// Standalone service state never shares the Desktop roster, updater or token.
/// Do not create directories here: only the service initializes its storage.
pub fn data_dir() -> Result<PathBuf> {
    resolve_dir(|key| std::env::var_os(key))
}

fn resolve_dir(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let dir = if let Some(dir) = var("LINGKONG_HOME") {
        PathBuf::from(dir)
    } else if cfg!(windows) {
        PathBuf::from(var("LOCALAPPDATA").context("请设置 LOCALAPPDATA 或 LINGKONG_HOME。")?)
            .join("LingKong")
            .join("Web")
    } else if let Some(dir) = var("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        PathBuf::from(dir).join("lingkong")
    } else {
        PathBuf::from(var("HOME").context("请设置 HOME 或 LINGKONG_HOME。")?)
            .join(".config")
            .join("lingkong")
    };
    ensure!(
        dir.is_absolute() && !dir.components().any(|c| c == Component::ParentDir),
        "灵控数据目录必须是绝对路径，不能包含上级目录。"
    );
    #[cfg(windows)]
    ensure!(
        matches!(dir.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))),
        "请使用本机磁盘上的灵控数据目录。"
    );
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_state_never_defaults_to_working_directory() {
        assert!(resolve_dir(|_| None).is_err());
        let root = std::env::temp_dir().join("test-home");
        for bad in [PathBuf::new(), PathBuf::from("local"), root.join("..")] {
            assert!(
                resolve_dir(|key| Some(
                    if key == "LINGKONG_HOME" {
                        bad.clone()
                    } else {
                        root.clone()
                    }
                    .into_os_string()
                ))
                .is_err()
            );
        }
        assert_eq!(
            resolve_dir(|_| Some(root.clone().into_os_string())).unwrap(),
            root
        );
        let default = resolve_dir(|key| {
            matches!(key, "HOME" | "LOCALAPPDATA").then(|| root.clone().into_os_string())
        })
        .unwrap();
        assert_eq!(
            default,
            if cfg!(windows) {
                root.join("LingKong/Web")
            } else {
                root.join(".config/lingkong")
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn xdg_precedes_home() {
        let resolve = |xdg: &str| {
            resolve_dir(|key| match key {
                "XDG_CONFIG_HOME" => Some(xdg.into()),
                "HOME" => Some("/home/test".into()),
                _ => None,
            })
        };
        assert_eq!(
            resolve("/config").unwrap(),
            PathBuf::from("/config/lingkong")
        );
        assert_eq!(
            resolve("").unwrap(),
            PathBuf::from("/home/test/.config/lingkong")
        );
        assert!(resolve("relative").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_web_state_cannot_point_to_a_network_share() {
        assert!(resolve_dir(|_| Some(r"\\server\share\dir".into())).is_err());
    }
}
