use serde::Serialize;
use std::fs;
use std::time::{Duration, Instant};
use tracing::info;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct MemorySnapshot {
    pub rss_kib: u64,
    pub hwm_kib: u64,
}

impl MemorySnapshot {
    /// Reads real process memory counters from Linux `/proc/self/status`.
    pub fn current() -> Option<Self> {
        let status = fs::read_to_string("/proc/self/status").ok()?;
        let mut rss_kib = None;
        let mut hwm_kib = None;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                rss_kib = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok());
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                hwm_kib = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok());
            }
        }
        Some(Self {
            rss_kib: rss_kib?,
            hwm_kib: hwm_kib.unwrap_or(0),
        })
    }

    pub fn rss_mib(&self) -> f64 {
        self.rss_kib as f64 / 1024.0
    }

    pub fn hwm_mib(&self) -> f64 {
        self.hwm_kib as f64 / 1024.0
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PhaseReport {
    pub name: String,
    pub elapsed_ms: f64,
    pub rss_before_kib: Option<u64>,
    pub rss_after_kib: Option<u64>,
    pub hwm_after_kib: Option<u64>,
    pub detail: String,
}

pub struct PhaseTimer {
    name: String,
    started: Instant,
    mem_before: Option<MemorySnapshot>,
}

impl PhaseTimer {
    pub fn start(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            started: Instant::now(),
            mem_before: MemorySnapshot::current(),
        }
    }

    pub fn finish(self, detail: impl Into<String>) -> PhaseReport {
        let elapsed: Duration = self.started.elapsed();
        let mem_after = MemorySnapshot::current();
        let detail = detail.into();
        let report = PhaseReport {
            name: self.name,
            elapsed_ms: elapsed.as_secs_f64() * 1000.0,
            rss_before_kib: self.mem_before.map(|m| m.rss_kib),
            rss_after_kib: mem_after.map(|m| m.rss_kib),
            hwm_after_kib: mem_after.map(|m| m.hwm_kib),
            detail,
        };
        match mem_after {
            Some(m) => {
                let delta_kib = self
                    .mem_before
                    .map(|b| m.rss_kib as i64 - b.rss_kib as i64)
                    .unwrap_or(0);
                info!(
                    phase = %report.name,
                    elapsed_ms = format!("{:.2}", report.elapsed_ms),
                    rss_mib = format!("{:.2}", m.rss_mib()),
                    hwm_mib = format!("{:.2}", m.hwm_mib()),
                    delta_kib = delta_kib,
                    detail = %report.detail,
                    "PERF"
                );
            }
            None => {
                info!(
                    phase = %report.name,
                    elapsed_ms = format!("{:.2}", report.elapsed_ms),
                    detail = %report.detail,
                    "PERF"
                );
            }
        }
        report
    }
}
