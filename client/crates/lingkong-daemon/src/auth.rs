use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub fn secret() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn matches(value: &str, expected: &str) -> bool {
    value.len() == expected.len()
        && value
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

// Bind the listening socket first. A second daemon must never rotate the
// active process's credentials. No token in arguments, logs, or HTTP URLs.
pub struct TokenFile {
    path: PathBuf,
    pub value: String,
}

impl TokenFile {
    pub fn create(dir: &Path) -> Result<Self> {
        ensure!(
            dir.is_absolute() && dir.parent().is_some(),
            "请指定专用的绝对配置目录。"
        );
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir).context("无法创建灵控配置目录。")?;
        let meta = fs::symlink_metadata(dir)?;
        ensure!(
            meta.is_dir() && !meta.is_symlink(),
            "配置目录必须是本机独立目录。"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid takes no pointers and cannot fail.
            ensure!(
                meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
                "灵控配置目录须由当前用户所有，权限为 700。请使用专用目录。"
            );
        }
        let path = dir.join("daemon.token");
        if let Ok(previous) = path.symlink_metadata() {
            ensure!(
                previous.is_file()
                    && previous.len() == 32
                    && fs::read(&path)?.iter().all(u8::is_ascii_hexdigit),
                "本机凭据文件异常，已停止启动。"
            );
        }
        let tmp = dir.join(format!("{}.token", secret()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        let value = secret();
        let written = file
            .write_all(value.as_bytes())
            .and_then(|_| file.sync_all());
        drop(file);
        if let Err(e) = written.and_then(|_| fs::rename(&tmp, &path)) {
            let _ = fs::remove_file(tmp);
            return Err(e.into());
        }
        Ok(Self { path, value })
    }
}
impl Drop for TokenFile {
    fn drop(&mut self) {
        if fs::read_to_string(&self.path).is_ok_and(|s| matches(&s, &self.value)) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub const PAUSE: Duration = Duration::from_secs(30);
pub const DISCONNECT: Duration = Duration::from_secs(120);
pub const EXPIRE: Duration = Duration::from_secs(1800);

pub struct Browser {
    code: Option<String>,
    issued: Instant,
    token: Option<String>,
    pub seen: Instant,
    pub foreground: bool,
    attempts: u8,
    since: Instant,
}
impl Browser {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            code: None,
            issued: now,
            token: None,
            seen: now,
            foreground: false,
            attempts: 0,
            since: now,
        }
    }
    pub fn reset(&mut self) -> &str {
        *self = Self::new();
        self.code.insert(secret())
    }
    pub fn pair(&mut self, code: &str) -> Option<String> {
        if self.since.elapsed() >= Duration::from_secs(30) {
            self.attempts = 0;
            self.since = Instant::now();
        }
        self.attempts = self.attempts.saturating_add(1);
        if self.attempts > 12 || self.needs_code() || !matches(code, self.code.as_deref()?) {
            return None;
        }
        self.code.take();
        self.seen = Instant::now();
        Some(self.token.insert(secret()).clone())
    }
    pub fn valid(&self, token: &str) -> bool {
        self.seen.elapsed() < EXPIRE && self.token.as_ref().is_some_and(|t| matches(t, token))
    }
    pub fn needs_code(&self) -> bool {
        if self.token.is_some() {
            self.seen.elapsed() >= EXPIRE
        } else {
            self.issued.elapsed() >= Duration::from_secs(600)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pair_once_rotate_and_expire() {
        let mut b = Browser::new();
        let a = b.reset().to_string();
        assert!(!b.valid(&a));
        let t = b.pair(&a).unwrap();
        assert!(b.pair(&a).is_none());
        assert!(b.valid(&t));
        b.seen -= EXPIRE;
        assert!(!b.valid(&t));
        assert!(b.needs_code());
        let a = b.reset().to_string();
        for _ in 0..12 {
            assert!(b.pair("wrong").is_none());
        }
        assert!(b.pair(&a).is_none());
        b.since -= Duration::from_secs(31);
        assert!(b.pair(&a).is_some());
        assert!(!b.valid(&t));
        b.reset();
        b.issued -= Duration::from_secs(601);
        assert!(b.needs_code());
    }

    #[test]
    fn token_is_private_and_removed() {
        let dir = std::env::temp_dir().join(secret());
        let t = TokenFile::create(&dir).unwrap();
        let f = dir.join("daemon.token");
        assert_eq!(fs::read_to_string(&f).unwrap(), t.value);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(f.metadata().unwrap().mode() & 0o777, 0o600);
            assert_eq!(dir.metadata().unwrap().mode() & 0o777, 0o700);
        }
        drop(t);
        assert!(!f.exists());
        fs::remove_dir(dir).unwrap();
    }
}
