//! Lightweight structured logger for lingkong-relay.
//! Writes to stderr (captured by systemd/journald without interfering with the
//! stdout readiness line) and optionally to a size-rotated file when
//! LINGKONG_RELAY_LOG_DIR is set. Never logs credentials, tokens, tickets or bodies.
use parking_lot::Mutex;
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

const DEFAULT_MAX_FILE_BYTES: u64 = 10 * 1024 * 1024; // 10 MiB per file
const DEFAULT_MAX_ARCHIVES: usize = 5; // keep .1 .. .5 (~60 MiB max total)

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
}

impl Level {
    fn from_env(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "error" => Self::Error,
            "warn" | "warning" => Self::Warn,
            "debug" | "trace" => Self::Debug,
            _ => Self::Info,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }
}

struct FileSink {
    path: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
    max_archives: usize,
}

impl FileSink {
    fn open(dir: &Path, max_bytes: u64, max_archives: usize) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join("lingkong-relay.log");
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            path,
            file,
            written,
            max_bytes: max_bytes.max(4096),
            max_archives: max_archives.max(1),
        })
    }

    fn write_line(&mut self, line: &str) {
        let bytes = line.as_bytes();
        if self.written + bytes.len() as u64 > self.max_bytes {
            let _ = self.rotate();
        }
        if self.file.write_all(bytes).is_ok() {
            self.written += bytes.len() as u64;
        }
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        let _ = self.file.flush();
        for idx in (1..=self.max_archives).rev() {
            let src = if idx == 1 {
                self.path.clone()
            } else {
                PathBuf::from(format!("{}.{}", self.path.display(), idx - 1))
            };
            let dst = PathBuf::from(format!("{}.{}", self.path.display(), idx));
            if src.exists() {
                let _ = fs::rename(&src, &dst);
            }
        }
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

struct Logger {
    level: Level,
    log_dir: Option<PathBuf>,
    sink: Option<Mutex<FileSink>>,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

pub fn init() -> (&'static str, String) {
    let logger = LOGGER.get_or_init(|| {
        let level = env::var("LINGKONG_RELAY_LOG")
            .map(|v| Level::from_env(&v))
            .unwrap_or(Level::Info);
        let dir = env::var("LINGKONG_RELAY_LOG_DIR")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let sink = dir.as_ref().and_then(|d| {
            match FileSink::open(d, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_ARCHIVES) {
                Ok(s) => Some(Mutex::new(s)),
                Err(err) => {
                    eprintln!(
                        "{} WARN event=log_file_init_failed dir={} err={}",
                        format_utc_now(),
                        sanitize(&d.display().to_string()),
                        sanitize(&err.to_string())
                    );
                    None
                }
            }
        });
        Logger {
            level,
            log_dir: dir,
            sink,
        }
    });
    let dir_desc = logger
        .log_dir
        .as_ref()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "stderr-only".to_owned());
    (logger.level.as_str(), dir_desc)
}

pub fn enabled(level: Level) -> bool {
    let cur = LOGGER.get().map(|l| l.level).unwrap_or(Level::Info);
    level <= cur
}

pub fn emit(level: Level, event: &str, fields: std::fmt::Arguments<'_>) {
    if !enabled(level) {
        return;
    }
    let ts = format_utc_now();
    let line = format!("{ts} {} event={event} {fields}\n", level.as_str());
    eprint!("{line}");
    if let Some(logger) = LOGGER.get()
        && let Some(sink) = &logger.sink
    {
        sink.lock().write_line(&line);
    }
}

/// Strip control characters, newlines, and spaces to prevent log injection.
pub fn sanitize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(128));
    for ch in raw.chars().take(128) {
        if ch.is_control() || ch.is_whitespace() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() { "-".to_owned() } else { out }
}

/// Format current UTC time as `YYYY-MM-DDTHH:MM:SS.mmmZ` without extra dependencies.
pub fn format_utc_now() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format_utc_epoch(dur.as_secs(), dur.subsec_millis())
}

fn format_utc_epoch(secs: u64, millis: u32) -> String {
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let h = sod / 3600;
    let m = (sod % 3600) / 60;
    let s = sod % 60;
    // Howard Hinnant's civil-from-days algorithm (UTC Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{yr:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}.{millis:03}Z")
}

#[macro_export]
macro_rules! log_info {
    ($event:expr, $($arg:tt)*) => {
        $crate::log::emit($crate::log::Level::Info, $event, format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_warn {
    ($event:expr, $($arg:tt)*) => {
        $crate::log::emit($crate::log::Level::Warn, $event, format_args!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_epoch_formats_correctly() {
        assert_eq!(format_utc_epoch(0, 0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_utc_epoch(1_766_300_000, 42),
            "2025-12-21T06:53:20.042Z"
        );
    }

    #[test]
    fn sanitize_blocks_log_injection() {
        assert_eq!(
            sanitize("LK-123-456\nINFO fake=1"),
            "LK-123-456_INFO_fake=1"
        );
        assert_eq!(sanitize(""), "-");
    }

    #[test]
    fn file_sink_rotates_when_exceeding_limit() {
        let dir = env::temp_dir().join(format!("lingkong-log-test-{}", uuid::Uuid::new_v4()));
        let mut sink = FileSink::open(&dir, 4096, 2).unwrap();
        let line = "x".repeat(2500) + "\n";
        sink.write_line(&line);
        sink.write_line(&line); // triggers rotation on second write
        assert!(dir.join("lingkong-relay.log").exists());
        assert!(dir.join("lingkong-relay.log.1").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
