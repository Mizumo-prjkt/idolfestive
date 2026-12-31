use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read as _, Write as _};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::resolver::{DataSourceMode, RegionInitMode};
use crate::sysmon::send_process_signal;
use crate::web_auth::read_local_ipc_token;

pub const RUNTIME_STATE_FILE: &str = ".idolfestive-runtime.json";
pub const SERVER_LOG_FILE: &str = "runtime_server.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeEnvironment {
    Standard,
    Flatpak,
    Termux,
    AndroidApk,
    Container,
}

impl RuntimeEnvironment {
    pub fn detect() -> Self {
        if std::env::var("IDOLFESTIVE_ANDROID_APK")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        {
            return Self::AndroidApk;
        }
        if Path::new("/.flatpak-info").exists() || std::env::var_os("FLATPAK_ID").is_some() {
            return Self::Flatpak;
        }
        if std::env::var_os("TERMUX_VERSION").is_some()
            || std::env::var_os("PREFIX")
                .and_then(|p| p.into_string().ok())
                .is_some_and(|p| p.contains("com.termux"))
        {
            return Self::Termux;
        }
        #[cfg(target_os = "android")]
        {
            return Self::AndroidApk;
        }
        #[cfg(not(target_os = "android"))]
        {
            if Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists() {
                return Self::Container;
            }
            Self::Standard
        }
    }

    pub fn api_name(self) -> &'static str {
        match self {
            Self::Standard => "desktop",
            Self::Flatpak => "flatpak",
            Self::Termux => "termux",
            Self::AndroidApk => "android-apk",
            Self::Container => "container",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard host",
            Self::Flatpak => "Flatpak sandbox",
            Self::Termux => "Termux / Android",
            Self::AndroidApk => "Android Server APK",
            Self::Container => "Container",
        }
    }

    pub fn prefers_foreground(self) -> bool {
        !matches!(self, Self::Standard)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerRunMode {
    Auto,
    Daemon,
    Foreground,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedRunMode {
    Daemon,
    Foreground,
}

impl ServerRunMode {
    pub fn parse_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "daemon" | "background" => Self::Daemon,
            "foreground" | "non-daemon" | "nondaemon" | "attached" => Self::Foreground,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Daemon => "daemon",
            Self::Foreground => "foreground",
        }
    }

    pub fn resolve_for_env(self, env: RuntimeEnvironment) -> ResolvedRunMode {
        match self {
            Self::Daemon => ResolvedRunMode::Daemon,
            Self::Foreground => ResolvedRunMode::Foreground,
            Self::Auto => {
                if env.prefers_foreground() {
                    ResolvedRunMode::Foreground
                } else {
                    ResolvedRunMode::Daemon
                }
            }
        }
    }
}

impl ResolvedRunMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Daemon => "daemon",
            Self::Foreground => "foreground",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Daemon => "Daemon",
            Self::Foreground => "Foreground",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DaemonRuntimeInfo {
    pub pid: u32,
    pub bind_address: String,
    pub mode: String,
    pub data_mode: String,
    pub region_mode: String,
    pub log_file: String,
    pub started_at_unix: i64,
}

impl DaemonRuntimeInfo {
    pub fn is_daemon(&self) -> bool {
        self.mode.eq_ignore_ascii_case("daemon")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceRuntimeStatus {
    Running {
        info: DaemonRuntimeInfo,
        listening: bool,
    },
    Stopped {
        cleaned_stale: bool,
    },
}

pub struct RuntimeFileGuard {
    path: PathBuf,
    pid: u32,
}

impl Drop for RuntimeFileGuard {
    fn drop(&mut self) {
        if let Ok(raw) = fs::read_to_string(&self.path)
            && let Ok(info) = serde_json::from_str::<DaemonRuntimeInfo>(&raw)
            && info.pid == self.pid
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn runtime_state_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(RUNTIME_STATE_FILE)
}

pub fn server_log_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(SERVER_LOG_FILE)
}

pub fn write_runtime_info(
    workspace_root: &Path,
    info: &DaemonRuntimeInfo,
) -> Result<RuntimeFileGuard> {
    let path = runtime_state_path(workspace_root);
    let tmp = workspace_root.join(format!("{}.{}.tmp", RUNTIME_STATE_FILE, info.pid));
    let payload = serde_json::to_string_pretty(info)?;
    fs::write(&tmp, payload)
        .with_context(|| format!("failed writing temporary runtime file {}", tmp.display()))?;
    fs::rename(&tmp, &path)
        .with_context(|| format!("failed replacing runtime state file {}", path.display()))?;
    Ok(RuntimeFileGuard {
        path,
        pid: info.pid,
    })
}

pub fn read_runtime_info(workspace_root: &Path) -> Option<DaemonRuntimeInfo> {
    let path = runtime_state_path(workspace_root);
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn remove_runtime_info_if_pid(workspace_root: &Path, pid: u32) {
    let path = runtime_state_path(workspace_root);
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(info) = serde_json::from_str::<DaemonRuntimeInfo>(&raw)
        && info.pid == pid
    {
        let _ = fs::remove_file(path);
    }
}

pub fn loopback_connect_target(bind_address: &str) -> String {
    if let Some(port) = bind_address.strip_prefix("0.0.0.0:") {
        format!("127.0.0.1:{}", port)
    } else if let Some(port) = bind_address.strip_prefix("[::]:") {
        format!("127.0.0.1:{}", port)
    } else if let Some(port) = bind_address.strip_prefix(":::") {
        format!("127.0.0.1:{}", port)
    } else {
        bind_address.to_string()
    }
}

pub fn probe_tcp_listening(bind_address: &str) -> bool {
    let target = loopback_connect_target(bind_address);
    let Ok(mut addrs) = target.to_socket_addrs() else {
        return false;
    };
    let Some(sock) = addrs.next() else {
        return false;
    };
    TcpStream::connect_timeout(&sock, Duration::from_millis(120)).is_ok()
}

pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let stat_path = format!("/proc/{}/stat", pid);
        let Ok(stat) = fs::read_to_string(&stat_path) else {
            return false;
        };
        // Field after the closing ')' of comm is the single-character process state.
        if let Some((_, rest)) = stat.rsplit_once(')') {
            let state = rest.trim_start().chars().next().unwrap_or('?');
            return state != 'Z' && state != 'X';
        }
        true
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

pub fn inspect_workspace_runtime(workspace_root: &Path) -> WorkspaceRuntimeStatus {
    let Some(info) = read_runtime_info(workspace_root) else {
        return WorkspaceRuntimeStatus::Stopped {
            cleaned_stale: false,
        };
    };

    let alive = if cfg!(unix) {
        is_process_alive(info.pid)
    } else {
        probe_tcp_listening(&info.bind_address)
    };
    if !alive {
        remove_runtime_info_if_pid(workspace_root, info.pid);
        return WorkspaceRuntimeStatus::Stopped {
            cleaned_stale: true,
        };
    }

    let listening = probe_tcp_listening(&info.bind_address);
    WorkspaceRuntimeStatus::Running { info, listening }
}

pub fn send_local_ipc_shutdown(workspace_root: &Path, bind_address: &str) -> Result<()> {
    let token = read_local_ipc_token(workspace_root)
        .context("local IPC token file missing or unreadable")?;
    let target = loopback_connect_target(bind_address);
    let sock = target
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next())
        .with_context(|| format!("could not resolve loopback target '{}'", target))?;

    let mut stream = TcpStream::connect_timeout(&sock, Duration::from_millis(500))
        .with_context(|| format!("failed connecting to {}", target))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));

    let req = format!(
        "POST /api/control/shutdown HTTP/1.1\r\nHost: {}\r\nX-IdolFestive-Local-Token: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        target, token
    );
    stream
        .write_all(req.as_bytes())
        .context("failed sending shutdown request")?;
    let _ = stream.flush();

    let mut resp = [0u8; 256];
    let n = stream.read(&mut resp).unwrap_or(0);
    let header_line = String::from_utf8_lossy(&resp[..n]);
    if header_line.starts_with("HTTP/1.1 200") || header_line.starts_with("HTTP/1.0 200") {
        Ok(())
    } else {
        bail!(
            "shutdown endpoint returned unexpected response: {}",
            header_line.lines().next().unwrap_or("<empty>")
        )
    }
}

pub fn stop_workspace_server(
    workspace_root: &Path,
    timeout: Duration,
) -> Result<Option<DaemonRuntimeInfo>> {
    let WorkspaceRuntimeStatus::Running { info, listening } =
        inspect_workspace_runtime(workspace_root)
    else {
        return Ok(None);
    };

    let mut signaled = false;
    if listening && send_local_ipc_shutdown(workspace_root, &info.bind_address).is_ok() {
        signaled = true;
    }

    let wait_ipc = Duration::from_millis(2500).min(timeout);
    let started = Instant::now();
    if signaled {
        while started.elapsed() < wait_ipc {
            if !is_process_alive(info.pid) {
                remove_runtime_info_if_pid(workspace_root, info.pid);
                return Ok(Some(info));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    // Fallback to SIGTERM on Unix if IPC shutdown did not exit or was unavailable.
    #[cfg(unix)]
    {
        if is_process_alive(info.pid) {
            let _ = send_process_signal(info.pid, false);
        }
    }

    while started.elapsed() < timeout {
        if !is_process_alive(info.pid) {
            remove_runtime_info_if_pid(workspace_root, info.pid);
            return Ok(Some(info));
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    if cfg!(not(unix)) && !probe_tcp_listening(&info.bind_address) {
        remove_runtime_info_if_pid(workspace_root, info.pid);
        return Ok(Some(info));
    }

    bail!(
        "idolfestive (PID {}) did not exit within {:.1}s; stop it manually with `kill -9 {}` if stuck",
        info.pid,
        timeout.as_secs_f64(),
        info.pid
    )
}

pub fn spawn_detached_server_process(
    bin: &Path,
    workspace_root: &Path,
    reference_root: Option<&Path>,
    data_mode: DataSourceMode,
    region_mode: RegionInitMode,
    bind_address: &str,
) -> Result<(Child, PathBuf)> {
    let log_path = server_log_path(workspace_root);
    let mut log_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&log_path)
        .with_context(|| format!("failed opening server log {}", log_path.display()))?;
    let _ = writeln!(
        log_file,
        "[{}] Starting detached daemon: {} --daemon-worker --data-mode {} --region-mode {} --bind {}",
        Utc::now().format("%H:%M:%S"),
        bin.display(),
        data_mode,
        region_mode,
        bind_address
    );
    let _ = log_file.flush();
    let stderr_file = log_file
        .try_clone()
        .context("failed cloning daemon log handle for stderr")?;

    let mut cmd = Command::new(bin);
    cmd.arg("--daemon-worker")
        .arg("--data-mode")
        .arg(data_mode.to_string())
        .arg("--region-mode")
        .arg(region_mode.to_string())
        .arg("--workspace-root")
        .arg(workspace_root)
        .arg("--bind")
        .arg(bind_address)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(stderr_file));

    if let Some(ref_root) = reference_root {
        cmd.arg("--reference-root").arg(ref_root);
    }

    // Place daemon worker in its own process group so parent terminal SIGINT does not kill it.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }

    let child = cmd
        .spawn()
        .with_context(|| format!("failed spawning detached daemon {}", bin.display()))?;
    Ok((child, log_path))
}

pub fn wait_for_spawned_daemon(
    child: &mut Child,
    workspace_root: &Path,
    bind_address: &str,
    data_mode: DataSourceMode,
    region_mode: RegionInitMode,
    log_path: &Path,
    timeout: Duration,
) -> Result<DaemonRuntimeInfo> {
    let started = Instant::now();
    let pid = child.id();

    while started.elapsed() < timeout {
        if let Some(status) = child.try_wait().context("failed polling daemon child")? {
            let tail = read_log_tail(log_path, 8).join("\n");
            let code_desc = match status.code() {
                Some(code) => format!("exit code {}", code),
                None => "terminated by signal".to_string(),
            };
            if tail.is_empty() {
                bail!(
                    "daemon process (PID {}) exited early ({}). Inspect {}",
                    pid,
                    code_desc,
                    log_path.display()
                );
            }
            bail!(
                "daemon process (PID {}) exited early ({}):\n{}",
                pid,
                code_desc,
                tail
            );
        }

        if probe_tcp_listening(bind_address) {
            if let Some(info) = read_runtime_info(workspace_root)
                && info.pid == pid
            {
                return Ok(info);
            }
            return Ok(DaemonRuntimeInfo {
                pid,
                bind_address: bind_address.to_string(),
                mode: ResolvedRunMode::Daemon.as_str().to_string(),
                data_mode: data_mode.to_string(),
                region_mode: region_mode.to_string(),
                log_file: log_path.display().to_string(),
                started_at_unix: Utc::now().timestamp(),
            });
        }

        std::thread::sleep(Duration::from_millis(150));
    }

    let tail = read_log_tail(log_path, 6).join("\n");
    bail!(
        "daemon (PID {}) did not start listening on {} within {:.0}s (still starting or stalled). Recent log:\n{}",
        pid,
        bind_address,
        timeout.as_secs_f64(),
        tail
    )
}

pub fn read_log_tail(log_path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(content) = fs::read_to_string(log_path) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = content
        .lines()
        .rev()
        .take(max_lines.max(1))
        .map(ToOwned::to_owned)
        .collect();
    lines.reverse();
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_run_mode_resolves_conservatively_in_sandboxes_and_termux() {
        assert_eq!(
            ServerRunMode::Auto.resolve_for_env(RuntimeEnvironment::Standard),
            ResolvedRunMode::Daemon
        );
        assert_eq!(
            ServerRunMode::Auto.resolve_for_env(RuntimeEnvironment::Flatpak),
            ResolvedRunMode::Foreground
        );
        assert_eq!(
            ServerRunMode::Auto.resolve_for_env(RuntimeEnvironment::Termux),
            ResolvedRunMode::Foreground
        );
        assert_eq!(
            ServerRunMode::Auto.resolve_for_env(RuntimeEnvironment::AndroidApk),
            ResolvedRunMode::Foreground
        );
        assert_eq!(RuntimeEnvironment::AndroidApk.api_name(), "android-apk");
        assert_eq!(RuntimeEnvironment::Termux.api_name(), "termux");
        assert_eq!(
            ServerRunMode::Auto.resolve_for_env(RuntimeEnvironment::Container),
            ResolvedRunMode::Foreground
        );
        assert_eq!(
            ServerRunMode::Daemon.resolve_for_env(RuntimeEnvironment::Termux),
            ResolvedRunMode::Daemon
        );
        assert_eq!(
            ServerRunMode::Foreground.resolve_for_env(RuntimeEnvironment::Standard),
            ResolvedRunMode::Foreground
        );
        assert_eq!(ServerRunMode::parse_lossy("background"), ServerRunMode::Daemon);
        assert_eq!(ServerRunMode::parse_lossy("non-daemon"), ServerRunMode::Foreground);
        assert_eq!(ServerRunMode::parse_lossy("unknown"), ServerRunMode::Auto);
    }

    #[test]
    fn runtime_file_guard_writes_atomically_and_cleans_stale_dead_pids() {
        let dir = std::env::temp_dir().join(format!(
            "idolfestive_daemon_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let live_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let live_addr = live_listener.local_addr().unwrap().to_string();
        let self_pid = std::process::id();
        let info = DaemonRuntimeInfo {
            pid: self_pid,
            bind_address: live_addr,
            mode: "daemon".to_string(),
            data_mode: "auto".to_string(),
            region_mode: "en".to_string(),
            log_file: dir.join(SERVER_LOG_FILE).display().to_string(),
            started_at_unix: 1_700_000_000,
        };

        {
            let _guard = write_runtime_info(&dir, &info).unwrap();
            assert_eq!(read_runtime_info(&dir), Some(info.clone()));
            match inspect_workspace_runtime(&dir) {
                WorkspaceRuntimeStatus::Running { info: live, .. } => {
                    assert_eq!(live.pid, self_pid);
                }
                other => panic!("expected Running status for live self PID, got {:?}", other),
            }
        }
        drop(live_listener);
        assert_eq!(read_runtime_info(&dir), None);

        // Stale dead PID (with closed port on non-Unix) should be cleaned automatically on inspect.
        let stale = DaemonRuntimeInfo {
            pid: 999_999_999,
            ..info
        };
        let path = runtime_state_path(&dir);
        fs::write(&path, serde_json::to_string_pretty(&stale).unwrap()).unwrap();
        assert_eq!(
            inspect_workspace_runtime(&dir),
            WorkspaceRuntimeStatus::Stopped {
                cleaned_stale: true
            }
        );
        assert!(!path.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
