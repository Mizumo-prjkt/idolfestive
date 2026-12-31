use chrono::Utc;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const DEFAULT_CAPACITY: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpRequestRecord {
    pub id: u64,
    pub timestamp_utc: String,
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub status: u16,
    pub latency_ms: f64,
    pub remote_addr: String,
    pub effective_client_ip: String,
    pub forwarded_for: Option<String>,
    pub real_ip: Option<String>,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub referer: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpLogSnapshot {
    pub total_recorded: u64,
    pub buffered: usize,
    pub records: Vec<HttpRequestRecord>,
}

/// Bounded in-memory ring buffer of real HTTP requests with optional JSONL persistence.
pub struct HttpRequestLog {
    next_id: AtomicU64,
    capacity: usize,
    entries: Mutex<VecDeque<HttpRequestRecord>>,
    jsonl_path: Option<PathBuf>,
}

impl HttpRequestLog {
    pub fn new(capacity: usize, jsonl_path: Option<PathBuf>) -> Self {
        let cap = capacity.max(16);
        let mut initial = VecDeque::with_capacity(cap);
        let mut max_id = 0u64;

        if let Some(path) = &jsonl_path
            && let Ok(existing) = read_jsonl_records(path, cap)
        {
            for rec in existing {
                max_id = max_id.max(rec.id);
                if initial.len() >= cap {
                    initial.pop_front();
                }
                initial.push_back(rec);
            }
        }

        Self {
            next_id: AtomicU64::new(max_id + 1),
            capacity: cap,
            entries: Mutex::new(initial),
            jsonl_path,
        }
    }

    pub fn with_default_capacity(jsonl_path: Option<PathBuf>) -> Self {
        Self::new(DEFAULT_CAPACITY, jsonl_path)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        method: String,
        path: String,
        query: Option<String>,
        status: u16,
        latency_ms: f64,
        remote_addr: String,
        forwarded_for: Option<String>,
        real_ip: Option<String>,
        host: Option<String>,
        origin: Option<String>,
        referer: Option<String>,
        user_agent: Option<String>,
    ) -> HttpRequestRecord {
        let effective_client_ip = resolve_client_ip(
            forwarded_for.as_deref(),
            real_ip.as_deref(),
            &remote_addr,
        );
        let rec = HttpRequestRecord {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            timestamp_utc: Utc::now().to_rfc3339(),
            method,
            path,
            query,
            status,
            latency_ms,
            remote_addr,
            effective_client_ip,
            forwarded_for,
            real_ip,
            host,
            origin,
            referer,
            user_agent,
        };

        {
            let mut guard = self.entries.lock();
            if guard.len() >= self.capacity {
                guard.pop_front();
            }
            guard.push_back(rec.clone());
        }

        if let Some(log_path) = &self.jsonl_path
            && let Ok(line) = serde_json::to_string(&rec)
            && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path)
        {
            let _ = writeln!(file, "{}", line);
        }

        rec
    }

    pub fn snapshot(&self, limit: usize) -> HttpLogSnapshot {
        let guard = self.entries.lock();
        let records: Vec<HttpRequestRecord> = guard
            .iter()
            .rev()
            .take(limit.max(1))
            .cloned()
            .collect();
        HttpLogSnapshot {
            total_recorded: self.next_id.load(Ordering::Relaxed).saturating_sub(1),
            buffered: guard.len(),
            records,
        }
    }

    pub fn clear(&self) {
        self.entries.lock().clear();
        if let Some(log_path) = &self.jsonl_path {
            let _ = fs::write(log_path, "");
        }
    }
}

pub fn resolve_client_ip(
    forwarded_for: Option<&str>,
    real_ip: Option<&str>,
    remote_addr: &str,
) -> String {
    if let Some(xff) = forwarded_for
        && let Some(first) = xff.split(',').next()
    {
        let trimmed = first.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(rip) = real_ip {
        let trimmed = rip.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(sock) = remote_addr.parse::<std::net::SocketAddr>() {
        return sock.ip().to_string();
    }
    remote_addr.to_string()
}

pub fn read_jsonl_records(path: &Path, max_records: usize) -> anyhow::Result<Vec<HttpRequestRecord>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = fs::File::open(path)?;
    let reader = BufReader::new(file);
    let mut ring = VecDeque::with_capacity(max_records.max(1));
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<HttpRequestRecord>(trimmed) {
            if ring.len() >= max_records.max(1) {
                ring.pop_front();
            }
            ring.push_back(rec);
        }
    }
    Ok(ring.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_client_ip_priority_and_persists_jsonl() {
        assert_eq!(
            resolve_client_ip(Some("203.0.113.10, 10.0.0.1"), Some("10.0.0.2"), "127.0.0.1:4444"),
            "203.0.113.10"
        );
        assert_eq!(
            resolve_client_ip(None, Some("198.51.100.7"), "127.0.0.1:4444"),
            "198.51.100.7"
        );
        assert_eq!(resolve_client_ip(None, None, "192.168.1.50:51234"), "192.168.1.50");

        let tmp = std::env::temp_dir().join(format!("idolfestive_http_log_{}.jsonl", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let log = HttpRequestLog::new(32, Some(tmp.clone()));
        log.record(
            "POST".into(),
            "/login/startup".into(),
            None,
            200,
            12.4,
            "127.0.0.1:50000".into(),
            None,
            None,
            Some("127.0.0.1:8080".into()),
            None,
            None,
            Some("UnityPlayer".into()),
        );
        let snap = log.snapshot(10);
        assert_eq!(snap.records.len(), 1);
        assert_eq!(snap.records[0].effective_client_ip, "127.0.0.1");

        let reloaded = read_jsonl_records(&tmp, 10).unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].path, "/login/startup");
        let _ = fs::remove_file(&tmp);
    }
}
