use anyhow::Result;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightEventEntry {
    pub seq: u64,
    pub timestamp: DateTime<Local>,
    pub session_id: String,
    pub kind: String,
    pub payload: serde_json::Value,
    pub frame_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightSessionSummary {
    pub session_id: String,
    pub dir_path: String,
    pub event_count: usize,
    pub frame_count: usize,
    pub updated_at: String,
}

pub struct FlightRecorder {
    base_dir: PathBuf,
    max_sessions: usize,
    seq: AtomicU64,
}

impl FlightRecorder {
    pub fn new(base_dir: PathBuf, max_sessions: usize) -> Self {
        let _ = fs::create_dir_all(&base_dir);
        Self {
            base_dir,
            max_sessions: max_sessions.max(5),
            seq: AtomicU64::new(1),
        }
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Rolling retention: keeps at most `max_sessions` newest flight directories to prevent disk bloat.
    pub fn prune_old_sessions(&self) {
        let Ok(entries) = fs::read_dir(&self.base_dir) else {
            return;
        };
        let mut dirs: Vec<(PathBuf, std::time::SystemTime)> = entries
            .flatten()
            .filter_map(|ent| {
                let p = ent.path();
                if !p.is_dir() {
                    return None;
                }
                let mtime = ent
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                Some((p, mtime))
            })
            .collect();

        if dirs.len() <= self.max_sessions {
            return;
        }
        // Sort newest first, remove tail
        dirs.sort_by(|a, b| b.1.cmp(&a.1));
        for (old_dir, _) in dirs.into_iter().skip(self.max_sessions) {
            let _ = fs::remove_dir_all(old_dir);
        }
    }

    pub fn append_event(
        &self,
        session_id: &str,
        kind: &str,
        payload: serde_json::Value,
        frame_path: Option<String>,
    ) -> Result<()> {
        let session_dir = self.base_dir.join(sanitize_id(session_id));
        fs::create_dir_all(&session_dir)?;
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let entry = FlightEventEntry {
            seq,
            timestamp: Local::now(),
            session_id: session_id.to_string(),
            kind: kind.to_string(),
            payload,
            frame_path,
        };
        let line = serde_json::to_string(&entry)?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(session_dir.join("events.jsonl"))?;
        writeln!(f, "{}", line)?;
        Ok(())
    }

    pub fn save_frame_and_event(
        &self,
        session_id: &str,
        kind: &str,
        payload: serde_json::Value,
        image_bytes: &[u8],
        ext: &str,
    ) -> Result<PathBuf> {
        let session_dir = self.base_dir.join(sanitize_id(session_id));
        let frames_dir = session_dir.join("frames");
        fs::create_dir_all(&frames_dir)?;
        let seq = self.seq.load(Ordering::Relaxed);
        let fname = format!("frame_{:05}.{}", seq, ext);
        let full_path = frames_dir.join(&fname);
        fs::write(&full_path, image_bytes)?;
        self.append_event(
            session_id,
            kind,
            payload,
            Some(full_path.to_string_lossy().to_string()),
        )?;
        Ok(full_path)
    }

    pub fn list_sessions(&self, limit: usize) -> Vec<FlightSessionSummary> {
        let Ok(entries) = fs::read_dir(&self.base_dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ent in entries.flatten() {
            let path = ent.path();
            if !path.is_dir() {
                continue;
            }
            let session_id = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let events_file = path.join("events.jsonl");
            let event_count = if events_file.exists() {
                fs::File::open(&events_file)
                    .map(|f| BufReader::new(f).lines().count())
                    .unwrap_or(0)
            } else {
                0
            };
            let frames_dir = path.join("frames");
            let frame_count = fs::read_dir(&frames_dir).map(|rd| rd.count()).unwrap_or(0);
            let updated_at = ent
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .map(|t| {
                    let dt: DateTime<Local> = t.into();
                    dt.format("%Y-%m-%d %H:%M:%S").to_string()
                })
                .unwrap_or_default();
            out.push(FlightSessionSummary {
                session_id,
                dir_path: path.to_string_lossy().to_string(),
                event_count,
                frame_count,
                updated_at,
            });
        }
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        out.truncate(limit);
        out
    }

    pub fn read_session_events(&self, session_id: &str, limit: usize) -> Vec<FlightEventEntry> {
        let events_file = self
            .base_dir
            .join(sanitize_id(session_id))
            .join("events.jsonl");
        let Ok(file) = fs::File::open(events_file) else {
            return Vec::new();
        };
        let mut items: Vec<FlightEventEntry> = BufReader::new(file)
            .lines()
            .map_while(Result::ok)
            .filter_map(|l| serde_json::from_str::<FlightEventEntry>(&l).ok())
            .collect();
        if items.len() > limit {
            items = items.split_off(items.len() - limit);
        }
        items
    }
}

fn sanitize_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}
