use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub name: String,
    pub state: String,
    pub threads: u32,
    pub rss_kib: u64,
    pub cmdline: String,
    pub is_idolfestive: bool,
    pub is_owned_by_current_user: bool,
    pub is_self: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessSnapshot {
    pub captured_at_utc: String,
    pub current_uid: u32,
    pub total_scanned: usize,
    pub processes: Vec<ProcessInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IrqEntry {
    pub irq_id: String,
    pub per_cpu: Vec<u64>,
    pub total: u64,
    pub controller: String,
    pub devices: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct IrqSnapshot {
    pub captured_at_ms: i64,
    pub captured_at_utc: String,
    pub cpu_columns: Vec<String>,
    pub total_interrupts: u64,
    pub entries: Vec<IrqEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IrqRateRow {
    pub irq_id: String,
    pub total: u64,
    pub delta: u64,
    pub rate_per_sec: f64,
    pub per_cpu: Vec<u64>,
    pub controller: String,
    pub devices: String,
}

pub fn current_linux_uid() -> u32 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| parse_uid_from_status(&s))
        .unwrap_or(0)
}

fn parse_uid_from_status(status: &str) -> Option<u32> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse::<u32>().ok();
        }
    }
    None
}

fn parse_u64_status_field(status: &str, prefix: &str) -> u64 {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix(prefix) {
            return rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
        }
    }
    0
}

fn parse_str_status_field(status: &str, prefix: &str) -> String {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    String::new()
}

fn read_single_process(pid: u32, my_uid: u32, my_pid: u32) -> Option<ProcessInfo> {
    let proc_dir = Path::new("/proc").join(pid.to_string());
    let status = fs::read_to_string(proc_dir.join("status")).ok()?;
    let name = parse_str_status_field(&status, "Name:");
    if name.is_empty() {
        return None;
    }
    let state = parse_str_status_field(&status, "State:");
    let ppid = parse_u64_status_field(&status, "PPid:") as u32;
    let threads = parse_u64_status_field(&status, "Threads:") as u32;
    let rss_kib = parse_u64_status_field(&status, "VmRSS:");
    let uid = parse_uid_from_status(&status).unwrap_or(u32::MAX);

    let cmdline_raw = fs::read(proc_dir.join("cmdline")).unwrap_or_default();
    let cmdline = if cmdline_raw.is_empty() {
        format!("[{}]", name)
    } else {
        cmdline_raw
            .split(|&b| b == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    };

    let lower_name = name.to_ascii_lowercase();
    let lower_cmd = cmdline.to_ascii_lowercase();
    let is_idolfestive = lower_name.contains("idolfestive") || lower_cmd.contains("idolfestive");

    Some(ProcessInfo {
        pid,
        ppid,
        uid,
        name,
        state,
        threads: threads.max(1),
        rss_kib,
        cmdline,
        is_idolfestive,
        is_owned_by_current_user: uid == my_uid,
        is_self: pid == my_pid,
    })
}

pub fn read_processes(idolfestive_only: bool, limit: usize) -> Result<ProcessSnapshot> {
    let my_uid = current_linux_uid();
    let my_pid = std::process::id();
    let entries = fs::read_dir("/proc").context("failed to read /proc directory")?;

    let mut total_scanned = 0usize;
    let mut processes = Vec::new();
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        total_scanned += 1;
        if let Some(info) = read_single_process(pid, my_uid, my_pid) {
            if idolfestive_only && !info.is_idolfestive {
                continue;
            }
            processes.push(info);
        }
    }

    processes.sort_by(|a, b| {
        b.is_idolfestive
            .cmp(&a.is_idolfestive)
            .then_with(|| b.rss_kib.cmp(&a.rss_kib))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    if limit > 0 && processes.len() > limit {
        processes.truncate(limit);
    }

    Ok(ProcessSnapshot {
        captured_at_utc: Utc::now().to_rfc3339(),
        current_uid: my_uid,
        total_scanned,
        processes,
    })
}

/// Sends SIGTERM or SIGKILL to a process owned by the current user, refusing PID 1 or self.
pub fn send_process_signal(pid: u32, force_kill: bool) -> Result<()> {
    if pid <= 1 {
        bail!("refusing to signal protected system PID {}", pid);
    }
    if pid == std::process::id() {
        bail!("refusing to signal current control-panel process PID {}", pid);
    }
    let my_uid = current_linux_uid();
    let Some(proc_info) = read_single_process(pid, my_uid, std::process::id()) else {
        bail!("process PID {} no longer exists", pid);
    };
    if !proc_info.is_owned_by_current_user {
        bail!(
            "refusing to signal PID {} ({}): owned by UID {}, current UID is {}",
            pid,
            proc_info.name,
            proc_info.uid,
            my_uid
        );
    }

    let sig = if force_kill { "-KILL" } else { "-TERM" };
    let status = Command::new("kill")
        .arg(sig)
        .arg(pid.to_string())
        .status()
        .with_context(|| format!("failed to invoke kill {} {}", sig, pid))?;
    if !status.success() {
        bail!("kill {} {} exited with status {}", sig, pid, status);
    }
    Ok(())
}

pub fn read_irq_snapshot() -> Result<IrqSnapshot> {
    let raw = fs::read_to_string("/proc/interrupts")
        .context("failed to read /proc/interrupts")?;
    parse_proc_interrupts(&raw)
}

pub fn parse_proc_interrupts(raw: &str) -> Result<IrqSnapshot> {
    let mut lines = raw.lines();
    let header = lines
        .next()
        .context("/proc/interrupts is empty")?;
    let cpu_columns: Vec<String> = header
        .split_whitespace()
        .map(ToOwned::to_owned)
        .collect();
    let cpu_count = cpu_columns.len();
    if cpu_count == 0 {
        bail!("failed to parse CPU header columns in /proc/interrupts");
    }

    let mut entries = Vec::new();
    let mut total_interrupts = 0u64;

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((irq_part, rest)) = trimmed.split_once(':') else {
            continue;
        };
        let irq_id = irq_part.trim().to_string();
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }

        let mut per_cpu = Vec::with_capacity(cpu_count);
        let mut idx = 0usize;
        while idx < tokens.len() && per_cpu.len() < cpu_count {
            if let Ok(val) = tokens[idx].parse::<u64>() {
                per_cpu.push(val);
                idx += 1;
            } else {
                break;
            }
        }
        if per_cpu.is_empty() {
            continue;
        }

        let total: u64 = per_cpu.iter().sum();
        total_interrupts = total_interrupts.saturating_add(total);

        let remainder = &tokens[idx..];
        let (controller, devices) = if remainder.is_empty() {
            (String::new(), String::new())
        } else if remainder.len() == 1 {
            (String::new(), remainder[0].to_string())
        } else {
            // Numeric IRQ lines carry controller + optional edge/level token before device list;
            // symbolic kernel lines (LOC, RES, CAL) carry a descriptive sentence directly.
            if irq_id.chars().all(|c| c.is_ascii_digit()) {
                (remainder[0].to_string(), remainder[1..].join(" "))
            } else {
                ("kernel".to_string(), remainder.join(" "))
            }
        };

        entries.push(IrqEntry {
            irq_id,
            per_cpu,
            total,
            controller,
            devices,
        });
    }

    let now = Utc::now();
    Ok(IrqSnapshot {
        captured_at_ms: now.timestamp_millis(),
        captured_at_utc: now.to_rfc3339(),
        cpu_columns,
        total_interrupts,
        entries,
    })
}

impl IrqSnapshot {
    pub fn compute_rates(&self, prev: Option<&IrqSnapshot>) -> Vec<IrqRateRow> {
        let elapsed_secs = prev
            .map(|p| ((self.captured_at_ms - p.captured_at_ms) as f64 / 1000.0).max(0.001))
            .unwrap_or(0.0);
        let prev_map: HashMap<&str, u64> = prev
            .map(|p| {
                p.entries
                    .iter()
                    .map(|e| (e.irq_id.as_str(), e.total))
                    .collect()
            })
            .unwrap_or_default();

        let mut rows: Vec<IrqRateRow> = self
            .entries
            .iter()
            .map(|e| {
                let delta = prev_map
                    .get(e.irq_id.as_str())
                    .map(|&old| e.total.saturating_sub(old))
                    .unwrap_or(0);
                let rate_per_sec = if elapsed_secs > 0.0 {
                    delta as f64 / elapsed_secs
                } else {
                    0.0
                };
                IrqRateRow {
                    irq_id: e.irq_id.clone(),
                    total: e.total,
                    delta,
                    rate_per_sec,
                    per_cpu: e.per_cpu.clone(),
                    controller: e.controller.clone(),
                    devices: e.devices.clone(),
                }
            })
            .collect();

        rows.sort_by(|a, b| {
            b.delta
                .cmp(&a.delta)
                .then_with(|| b.total.cmp(&a.total))
        });
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_real_linux_processes_and_interrupts() {
        let procs = read_processes(false, 25).unwrap();
        assert!(procs.total_scanned > 0);
        assert!(!procs.processes.is_empty());

        let irqs = read_irq_snapshot().unwrap();
        assert!(!irqs.cpu_columns.is_empty());
        assert!(!irqs.entries.is_empty());
        assert!(irqs.total_interrupts > 0);

        let rates = irqs.compute_rates(None);
        assert_eq!(rates.len(), irqs.entries.len());
    }
}
