use crate::logs::{LogLevel, LogSource, RuntimeLogHub};
use anyhow::{Context as _, Result, bail};
use chrono::Utc;
use idolfestive_clientdb::{
    AssetIndex, LocalCdnStore, OfflineReadinessReport, RegionSyncReport, sync_all_regions_for,
};
use idolfestive_core::{
    DataSourceMode, MemorySnapshot, PhaseReport, PhaseTimer, RegionInitMode, ResolvedPaths,
    ResolvedRunMode, RuntimeConfig, RuntimeEnvironment, ServerRunMode, WorkspaceRuntimeStatus,
    inspect_workspace_runtime, is_process_alive, read_log_tail, send_local_ipc_shutdown,
    server_log_path, spawn_detached_server_process, stop_workspace_server,
};
pub use idolfestive_core::probe_tcp_listening;
use idolfestive_gamedata::{LocaleRegistry, ServerStateStore};
use idolfestive_userdata::{UserDataStore, UserSummary};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct GuiLaunchOptions {
    workspace_root: PathBuf,
    reference_root: Option<PathBuf>,
    initial_mode: DataSourceMode,
    initial_region_mode: RegionInitMode,
}

impl GuiLaunchOptions {
    pub fn new(
        workspace_root: PathBuf,
        reference_root: Option<PathBuf>,
        initial_mode: DataSourceMode,
        initial_region_mode: RegionInitMode,
    ) -> Self {
        Self {
            workspace_root,
            reference_root,
            initial_mode,
            initial_region_mode,
        }
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn reference_root(&self) -> Option<&Path> {
        self.reference_root.as_deref()
    }

    pub fn initial_mode(&self) -> DataSourceMode {
        self.initial_mode
    }

    pub fn initial_region_mode(&self) -> RegionInitMode {
        self.initial_region_mode
    }
}

#[derive(Debug, Clone)]
pub struct MemberRow {
    pub id: i32,
    pub name: String,
    pub group: i32,
    pub birth_month: i32,
    pub birth_day: i32,
    pub card_count: usize,
}

#[derive(Debug, Clone)]
pub struct CardRow {
    pub id: i32,
    pub member_name: String,
    pub rarity: i32,
    pub attribute: i32,
    pub role: i32,
    pub passive_slots: i32,
}

#[derive(Debug, Clone)]
pub struct LiveRow {
    pub live_id: i32,
    pub name: String,
    pub member_group: i32,
    pub is_2d: bool,
    pub difficulty_count: usize,
}

#[derive(Debug, Clone)]
pub struct GachaSummaryRow {
    pub gacha_master_id: i32,
    pub title: String,
    pub draw_count: usize,
    pub group_count: usize,
}

#[derive(Debug, Clone)]
pub struct CatalogSummary {
    pub members: Vec<MemberRow>,
    pub cards: Vec<CardRow>,
    pub lives: Vec<LiveRow>,
    pub gachas: Vec<GachaSummaryRow>,
    pub trade_count: usize,
    pub trade_product_count: usize,
    pub mission_count: usize,
    pub difficulty_count: usize,
    pub training_tree_count: usize,
    pub ng_word_count: usize,
    pub asset_metapacks: usize,
    pub asset_packs: usize,
    pub assets_indexed: bool,
}

pub struct RuntimeSnapshot {
    pub region_init_mode: RegionInitMode,
    pub paths: Arc<ResolvedPaths>,
    pub config: RuntimeConfig,
    pub locales: Arc<LocaleRegistry>,
    pub userdata: Arc<UserDataStore>,
    pub serverstate: Arc<ServerStateStore>,
    pub region_reports: HashMap<String, RegionSyncReport>,
    pub startup_phases: Vec<PhaseReport>,
    pub total_load_ms: f64,
    pub memory: Option<MemorySnapshot>,
    pub catalog: CatalogSummary,
    pub users: Vec<UserSummary>,
    pub local_cdn: Arc<LocalCdnStore>,
    pub offline_readiness: OfflineReadinessReport,
}

pub enum LoadStatus {
    Loading { mode: DataSourceMode },
    Loaded(Arc<RuntimeSnapshot>),
    Failed { mode: DataSourceMode, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerLifecycle {
    Stopped,
    Starting {
        pid: u32,
        bind_address: String,
        run_mode: ResolvedRunMode,
    },
    Listening {
        pid: u32,
        bind_address: String,
        run_mode: ResolvedRunMode,
    },
    Failed {
        summary: String,
    },
}

pub struct ServerProcessState {
    child: Option<Child>,
    pub pid: Option<u32>,
    pub bind_address: String,
    pub mode: DataSourceMode,
    pub run_mode: ResolvedRunMode,
    pub attached_daemon: bool,
    pub last_error: Option<String>,
    pub log_file: Option<PathBuf>,
    pub lifecycle: ServerLifecycle,
    workspace_root: Option<PathBuf>,
    started_at: Option<Instant>,
    log_tail_stop: Option<Arc<AtomicBool>>,
}

impl Default for ServerProcessState {
    fn default() -> Self {
        Self {
            child: None,
            pid: None,
            bind_address: "0.0.0.0:8080".into(),
            mode: DataSourceMode::RealStatic,
            run_mode: ServerRunMode::Auto.resolve_for_env(RuntimeEnvironment::detect()),
            attached_daemon: false,
            last_error: None,
            log_file: None,
            lifecycle: ServerLifecycle::Stopped,
            workspace_root: None,
            started_at: None,
            log_tail_stop: None,
        }
    }
}

impl ServerProcessState {
    pub fn is_active(&mut self, logs: &RuntimeLogHub) -> bool {
        matches!(
            self.poll_exit(logs),
            ServerLifecycle::Starting { .. } | ServerLifecycle::Listening { .. }
        )
    }

    pub fn elapsed_start_secs(&self) -> Option<f64> {
        self.started_at.map(|t| t.elapsed().as_secs_f64())
    }

    fn stop_log_tailer(&mut self) {
        if let Some(flag) = self.log_tail_stop.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    /// Detects and attaches to an already-running workspace daemon/server (e.g. started via CLI `--daemon` or prior GUI run).
    pub fn attach_existing_if_running(
        &mut self,
        workspace_root: &Path,
        logs: &Arc<RuntimeLogHub>,
    ) -> Option<(u32, String, ResolvedRunMode, bool)> {
        if self.is_active(logs) {
            return None;
        }
        let WorkspaceRuntimeStatus::Running { info, listening } =
            inspect_workspace_runtime(workspace_root)
        else {
            return None;
        };
        let run_mode = if info.is_daemon() {
            ResolvedRunMode::Daemon
        } else {
            ResolvedRunMode::Foreground
        };
        let log_path = if info.log_file.trim().is_empty() {
            server_log_path(workspace_root)
        } else {
            PathBuf::from(&info.log_file)
        };
        self.stop_log_tailer();
        let tail_flag = spawn_log_file_tailer(log_path.clone(), info.pid, logs.clone());
        self.child = None;
        self.pid = Some(info.pid);
        self.bind_address = info.bind_address.clone();
        self.run_mode = run_mode;
        self.attached_daemon = info.is_daemon();
        self.last_error = None;
        self.log_file = Some(log_path);
        self.workspace_root = Some(workspace_root.to_path_buf());
        self.started_at = Some(Instant::now());
        self.log_tail_stop = Some(tail_flag);
        self.lifecycle = if listening {
            ServerLifecycle::Listening {
                pid: info.pid,
                bind_address: info.bind_address.clone(),
                run_mode,
            }
        } else {
            ServerLifecycle::Starting {
                pid: info.pid,
                bind_address: info.bind_address.clone(),
                run_mode,
            }
        };
        logs.info(
            LogSource::Gui,
            format!(
                "Attached to existing {} idolfestive (PID {}, bind={})",
                run_mode.label(),
                info.pid,
                info.bind_address
            ),
        );
        Some((info.pid, info.bind_address, run_mode, listening))
    }

    pub fn mark_listening(&mut self, logs: &RuntimeLogHub) -> Option<(u32, String, ResolvedRunMode)> {
        if let ServerLifecycle::Starting {
            pid,
            bind_address,
            run_mode,
        } = &self.lifecycle
        {
            let pid = *pid;
            let addr = bind_address.clone();
            let run_mode = *run_mode;
            let elapsed = self
                .started_at
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            self.lifecycle = ServerLifecycle::Listening {
                pid,
                bind_address: addr.clone(),
                run_mode,
            };
            logs.info(
                LogSource::Gui,
                format!(
                    "Server PID {} ({}) is listening on {} (ready in {:.1}s)",
                    pid,
                    run_mode.label(),
                    addr,
                    elapsed
                ),
            );
            return Some((pid, addr, run_mode));
        }
        None
    }

    /// Non-blocking check of child or attached daemon exit status (safe to call on the UI thread).
    pub fn poll_exit(&mut self, logs: &RuntimeLogHub) -> ServerLifecycle {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => return self.lifecycle.clone(),
                Ok(Some(status)) => {
                    let exited_pid = self.pid.unwrap_or(0);
                    self.child = None;
                    self.pid = None;
                    self.attached_daemon = false;
                    self.started_at = None;
                    self.stop_log_tailer();
                    let code_desc = match status.code() {
                        Some(code) => format!("exit code {}", code),
                        None => "terminated by signal".to_string(),
                    };
                    let detail = extract_recent_failure_detail(logs, self.log_file.as_deref());
                    let summary = if detail.is_empty() {
                        format!(
                            "idolfestive (PID {}) exited unexpectedly ({}). Open Runtime Logs -> Server for details.",
                            exited_pid, code_desc
                        )
                    } else {
                        format!(
                            "idolfestive (PID {}) exited ({}): {}",
                            exited_pid, code_desc, detail
                        )
                    };
                    self.last_error = Some(summary.clone());
                    self.lifecycle = ServerLifecycle::Failed {
                        summary: summary.clone(),
                    };
                    logs.error(LogSource::Gui, summary);
                    return self.lifecycle.clone();
                }
                Err(err) => {
                    self.child = None;
                    self.pid = None;
                    self.attached_daemon = false;
                    self.started_at = None;
                    self.stop_log_tailer();
                    let summary = format!("Failed polling server process status: {}", err);
                    self.last_error = Some(summary.clone());
                    self.lifecycle = ServerLifecycle::Failed {
                        summary: summary.clone(),
                    };
                    logs.error(LogSource::Gui, summary);
                    return self.lifecycle.clone();
                }
            }
        }

        // Attached external daemon (no local Child handle): verify PID liveness non-blockingly.
        if let Some(pid) = self.pid
            && matches!(
                self.lifecycle,
                ServerLifecycle::Starting { .. } | ServerLifecycle::Listening { .. }
            )
            && cfg!(unix)
            && !is_process_alive(pid)
        {
            self.pid = None;
            self.attached_daemon = false;
            self.started_at = None;
            self.stop_log_tailer();
            self.lifecycle = ServerLifecycle::Stopped;
            logs.info(
                LogSource::Gui,
                format!("Attached idolfestive daemon (PID {}) stopped.", pid),
            );
        }
        self.lifecycle.clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        workspace_root: &Path,
        reference_root: Option<&Path>,
        mode: DataSourceMode,
        region_mode: RegionInitMode,
        bind_address: &str,
        requested_run_mode: ServerRunMode,
        logs: &Arc<RuntimeLogHub>,
    ) -> Result<(u32, ResolvedRunMode)> {
        if self.is_active(logs) {
            return Ok((self.pid.unwrap_or(0), self.run_mode));
        }
        if let Some((pid, _, run_mode, _)) = self.attach_existing_if_running(workspace_root, logs) {
            return Ok((pid, run_mode));
        }

        let bin = locate_server_binary(workspace_root)?;
        let env = RuntimeEnvironment::detect();
        let resolved_mode = requested_run_mode.resolve_for_env(env);
        self.stop_log_tailer();

        if resolved_mode == ResolvedRunMode::Daemon {
            let (child, log_path) = spawn_detached_server_process(
                &bin,
                workspace_root,
                reference_root,
                mode,
                region_mode,
                bind_address,
            )?;
            let pid = child.id();
            let launch_banner = format!(
                "Launching detached daemon {} (PID {}, mode={}, region={}, bind={}, env={})",
                bin.display(),
                pid,
                mode,
                region_mode,
                bind_address,
                env.label()
            );
            logs.info(LogSource::Gui, launch_banner.clone());
            logs.push(LogSource::Server, LogLevel::Info, launch_banner);
            let tail_flag = spawn_log_file_tailer(log_path.clone(), pid, logs.clone());

            self.child = Some(child);
            self.pid = Some(pid);
            self.bind_address = bind_address.to_string();
            self.mode = mode;
            self.run_mode = ResolvedRunMode::Daemon;
            self.attached_daemon = true;
            self.last_error = None;
            self.log_file = Some(log_path);
            self.workspace_root = Some(workspace_root.to_path_buf());
            self.started_at = Some(Instant::now());
            self.log_tail_stop = Some(tail_flag);
            self.lifecycle = ServerLifecycle::Starting {
                pid,
                bind_address: bind_address.to_string(),
                run_mode: ResolvedRunMode::Daemon,
            };
            return Ok((pid, ResolvedRunMode::Daemon));
        }

        let log_path = server_log_path(workspace_root);
        let log_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .with_context(|| format!("failed opening server log {}", log_path.display()))?;
        let shared_log_file = Arc::new(Mutex::new(log_file));

        let mut cmd = Command::new(&bin);
        cmd.arg("--data-mode")
            .arg(mode.to_string())
            .arg("--region-mode")
            .arg(region_mode.to_string())
            .arg("--workspace-root")
            .arg(workspace_root)
            .arg("--bind")
            .arg(bind_address)
            .env("NO_COLOR", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(ref_root) = reference_root {
            cmd.arg("--reference-root").arg(ref_root);
        }

        let launch_banner = format!(
            "Launching foreground {} --data-mode {} --region-mode {} --bind {} (env={}, log: {})",
            bin.display(),
            mode,
            region_mode,
            bind_address,
            env.label(),
            log_path.display()
        );
        if let Ok(mut f) = shared_log_file.lock() {
            let _ = writeln!(f, "[{}] {}", Utc::now().format("%H:%M:%S"), launch_banner);
            let _ = f.flush();
        }
        logs.info(LogSource::Gui, launch_banner.clone());
        logs.push(LogSource::Server, LogLevel::Info, launch_banner);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to launch {}", bin.display()))?;
        let pid = child.id();

        if let Some(stdout) = child.stdout.take() {
            spawn_pipe_reader(stdout, "stdout", logs.clone(), shared_log_file.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_pipe_reader(stderr, "stderr", logs.clone(), shared_log_file);
        }

        self.child = Some(child);
        self.pid = Some(pid);
        self.bind_address = bind_address.to_string();
        self.mode = mode;
        self.run_mode = ResolvedRunMode::Foreground;
        self.attached_daemon = false;
        self.last_error = None;
        self.log_file = Some(log_path);
        self.workspace_root = Some(workspace_root.to_path_buf());
        self.started_at = Some(Instant::now());
        self.lifecycle = ServerLifecycle::Starting {
            pid,
            bind_address: bind_address.to_string(),
            run_mode: ResolvedRunMode::Foreground,
        };
        Ok((pid, ResolvedRunMode::Foreground))
    }

    pub fn stop(&mut self, logs: Option<&RuntimeLogHub>) -> Result<()> {
        let prev_pid = self.pid;
        let prev_mode = self.run_mode;
        self.stop_log_tailer();

        if let Some(ws) = self.workspace_root.as_deref() {
            if self.attached_daemon {
                let _ = stop_workspace_server(ws, Duration::from_secs(6));
            } else {
                let _ = send_local_ipc_shutdown(ws, &self.bind_address);
            }
        }

        if let Some(mut child) = self.child.take() {
            let wait_start = Instant::now();
            let mut exited = false;
            while wait_start.elapsed() < Duration::from_millis(1200) {
                if let Ok(Some(_)) = child.try_wait() {
                    exited = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(60));
            }
            if !exited {
                let _ = child.kill();
                let _ = child.wait();
            }
        }

        self.pid = None;
        self.attached_daemon = false;
        self.started_at = None;
        self.lifecycle = ServerLifecycle::Stopped;
        if let (Some(pid), Some(hub)) = (prev_pid, logs) {
            hub.info(
                LogSource::Gui,
                format!("Stopped {} idolfestive (PID {})", prev_mode.label(), pid),
            );
        }
        Ok(())
    }
}

impl Drop for ServerProcessState {
    fn drop(&mut self) {
        self.stop_log_tailer();
        // Keep detached background daemons alive when closing the GUI; only stop foreground children.
        if !self.attached_daemon && self.child.is_some() {
            let _ = self.stop(None);
        }
    }
}

fn spawn_log_file_tailer(
    log_path: PathBuf,
    pid: u32,
    logs: Arc<RuntimeLogHub>,
) -> Arc<AtomicBool> {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = stop_flag.clone();
    std::thread::spawn(move || {
        for line in read_log_tail(&log_path, 40) {
            if !line.trim().is_empty() {
                logs.ingest_server_line("daemon", &line);
            }
        }
        let mut offset = std::fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
        while !stop_clone.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(300));
            if cfg!(unix) && !is_process_alive(pid) {
                break;
            }
            let Ok(mut file) = File::open(&log_path) else {
                continue;
            };
            let len = file.metadata().map(|m| m.len()).unwrap_or(0);
            if len < offset {
                offset = 0;
            }
            if len == offset {
                continue;
            }
            if file.seek(SeekFrom::Start(offset)).is_ok() {
                let mut reader = BufReader::new(file);
                let mut line = String::new();
                while let Ok(n) = reader.read_line(&mut line) {
                    if n == 0 {
                        break;
                    }
                    offset += n as u64;
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        logs.ingest_server_line("daemon", trimmed);
                    }
                    line.clear();
                }
            }
        }
    });
    stop_flag
}

fn spawn_pipe_reader<R: std::io::Read + Send + 'static>(
    reader: R,
    stream: &'static str,
    logs: Arc<RuntimeLogHub>,
    log_file: Arc<Mutex<File>>,
) {
    std::thread::spawn(move || {
        let buf = BufReader::new(reader);
        for line in buf.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(mut f) = log_file.lock() {
                let _ = writeln!(f, "[{}] {}", stream, line);
                let _ = f.flush();
            }
            logs.ingest_server_line(stream, &line);
        }
    });
}

fn extract_recent_failure_detail(logs: &RuntimeLogHub, log_file: Option<&Path>) -> String {
    let tail = logs.recent_error_or_tail(LogSource::Server, 4);
    if !tail.is_empty() {
        return tail.join(" | ");
    }
    if let Some(path) = log_file
        && let Ok(content) = std::fs::read_to_string(path)
    {
        let lines: Vec<&str> = content
            .lines()
            .rev()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.contains("Launching "))
            .take(3)
            .collect();
        if !lines.is_empty() {
            return lines.into_iter().rev().collect::<Vec<_>>().join(" | ");
        }
    }
    String::new()
}

fn locate_server_binary(workspace_root: &Path) -> Result<PathBuf> {
    let bin_name = format!("idolfestive{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(&bin_name);
        if sibling.exists() {
            return Ok(sibling);
        }
    }
    for rel_dir in ["target/release", "target/debug"] {
        let candidate = workspace_root.join(rel_dir).join(&bin_name);
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    bail!(
        "{bin_name} binary not found next to idolfestive-gui or under target/{{release,debug}}; run `cargo build --bin idolfestive` first"
    )
}

/// Loads real config, dual-mode resolver report, manifests, masterdata, serverdata, and userdata.
/// Pass `include_asset_index = true` to also index the regional `asset_*.db` files.
pub fn load_runtime_snapshot(
    options: &GuiLaunchOptions,
    mode: DataSourceMode,
    region_mode: RegionInitMode,
    include_asset_index: bool,
) -> Result<RuntimeSnapshot> {
    let started = Instant::now();
    let mut phases = Vec::new();

    let t_resolve = PhaseTimer::start("data_source_resolve");
    let paths = Arc::new(ResolvedPaths::resolve(
        options.workspace_root(),
        options.reference_root(),
        mode,
    )?);
    phases.push(t_resolve.finish(format!(
        "effective_mode={} region_mode={}",
        paths.effective_mode, region_mode
    )));

    std::fs::create_dir_all(&paths.backup_dir)?;

    let t_cfg = PhaseTimer::start("config_load");
    let config = RuntimeConfig::load_or_create(&paths.config_json)?;
    phases.push(t_cfg.finish(format!(
        "addr={} resource={}",
        config.server_address, config.resource_config_type
    )));

    let t_clientdb = PhaseTimer::start("clientdb_verify");
    let region_reports = sync_all_regions_for(&paths, false, region_mode)?;
    let region_versions: HashMap<String, String> = region_reports
        .iter()
        .map(|(k, v)| (k.clone(), v.master_version.clone()))
        .collect();
    phases.push(t_clientdb.finish(format!(
        "region_mode={} regions={}",
        region_mode,
        region_versions.len()
    )));

    let t_locales = PhaseTimer::start("gamedata_and_locales");
    let locales = Arc::new(LocaleRegistry::load_for(
        &paths,
        &region_versions,
        false,
        region_mode,
    )?);
    phases.push(t_locales.finish(format!(
        "region_mode={} locales={}",
        region_mode,
        locales.locales.len()
    )));

    let (asset_index_opt, asset_metapacks, asset_packs, assets_indexed) = if include_asset_index {
        let t_assets = PhaseTimer::start("asset_index");
        let idx = AssetIndex::load_from_paths_for(&paths, region_mode)?;
        let mp = idx.metapacks.len();
        let pk = idx.packs.len();
        phases.push(t_assets.finish(format!("metapacks={} packs={}", mp, pk)));
        (Some(idx), mp, pk, true)
    } else {
        (None, 0, 0, false)
    };

    let t_local_cdn = PhaseTimer::start("local_cdn_index");
    let local_cdn = LocalCdnStore::discover(&paths, Some(&config.local_cdn_path));
    phases.push(t_local_cdn.finish(format!(
        "tars={} dirs={} entries={}",
        local_cdn.tar_archives.len(),
        local_cdn.unpacked_roots.len(),
        local_cdn.entry_count()
    )));
    let offline_readiness = local_cdn.evaluate_offline_readiness(
        &paths,
        &config,
        asset_index_opt.as_ref(),
        true,
    );

    let t_stores = PhaseTimer::start("userdata_and_serverstate");
    let userdata = Arc::new(UserDataStore::open(&paths.userdata_db)?);
    let serverstate = Arc::new(ServerStateStore::open(&paths.serverstate_db, false)?);
    let users = userdata.list_users(200)?;
    phases.push(t_stores.finish(format!("users={}", users.len())));

    let default_locale = locales.get(None);
    let master = &default_locale.masterdata;
    let dict = &default_locale.dictionary;

    let mut members: Vec<MemberRow> = master
        .members
        .values()
        .map(|m| MemberRow {
            id: m.id,
            name: dict.resolve(&m.name_key),
            group: m.member_group,
            birth_month: m.birth_month,
            birth_day: m.birth_day,
            card_count: master.cards_by_member.get(&m.id).map_or(0, Vec::len),
        })
        .collect();
    members.sort_by_key(|m| m.id);

    let member_names: HashMap<i32, String> = members
        .iter()
        .map(|m| (m.id, m.name.clone()))
        .collect();

    let mut cards: Vec<CardRow> = master
        .cards
        .values()
        .map(|c| CardRow {
            id: c.id,
            member_name: member_names
                .get(&c.member_m_id)
                .cloned()
                .unwrap_or_else(|| format!("Member #{}", c.member_m_id)),
            rarity: c.card_rarity_type,
            attribute: c.card_attribute,
            role: c.role,
            passive_slots: c.passive_skill_slot,
        })
        .collect();
    cards.sort_by_key(|c| c.id);

    let mut lives: Vec<LiveRow> = master
        .lives
        .values()
        .map(|l| LiveRow {
            live_id: l.live_id,
            name: dict.resolve(&l.name_key),
            member_group: l.member_group,
            is_2d: l.is_2d_live,
            difficulty_count: l.difficulty_ids.len(),
        })
        .collect();
    lives.sort_by_key(|l| l.live_id);

    let gachas: Vec<GachaSummaryRow> = locales
        .serverdata
        .gacha_list
        .iter()
        .map(|g| {
            let title = g
                .client_gacha
                .get("title")
                .and_then(|t| t.get("dot_under_text"))
                .and_then(|v| v.as_str())
                .unwrap_or("Untitled banner")
                .to_string();
            let draw_count = g
                .client_gacha
                .get("gacha_draws")
                .and_then(|v| v.as_array())
                .map_or(0, Vec::len);
            GachaSummaryRow {
                gacha_master_id: g.gacha_master_id,
                title,
                draw_count,
                group_count: g.gacha_groups.len(),
            }
        })
        .collect();

    let catalog = CatalogSummary {
        members,
        cards,
        lives,
        gachas,
        trade_count: locales.serverdata.trades.len(),
        trade_product_count: locales.serverdata.trade_products.len(),
        mission_count: master.missions.len(),
        difficulty_count: master.live_difficulties.len(),
        training_tree_count: master.training_trees.len(),
        ng_word_count: locales.serverdata.ng_words.len(),
        asset_metapacks,
        asset_packs,
        assets_indexed,
    };

    Ok(RuntimeSnapshot {
        region_init_mode: region_mode,
        paths,
        config,
        locales,
        userdata,
        serverstate,
        region_reports,
        startup_phases: phases,
        total_load_ms: started.elapsed().as_secs_f64() * 1000.0,
        memory: MemorySnapshot::current(),
        catalog,
        users,
        local_cdn: Arc::new(local_cdn),
        offline_readiness,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_real_reference_root() -> Option<PathBuf> {
        let candidate = PathBuf::from(std::env::var_os("IDOLFESTIVE_TEST_DATA_ROOT")?);
        if candidate.exists() {
            Some(candidate)
        } else {
            None
        }
    }

    #[test]
    fn loads_real_snapshot_in_en_only_and_rejects_missing_jp_and_empty_real_mode() {
        let Some(ref_root) = find_real_reference_root() else {
            return;
        };

        let temp_ws = std::env::temp_dir().join(format!(
            "idolfestive_gui_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp_ws);
        std::fs::create_dir_all(&temp_ws).unwrap();

        let opts = GuiLaunchOptions::new(
            temp_ws.clone(),
            Some(ref_root.clone()),
            DataSourceMode::SymlinkRef,
            RegionInitMode::EnOnly,
        );

        let snap = load_runtime_snapshot(
            &opts,
            DataSourceMode::SymlinkRef,
            RegionInitMode::EnOnly,
            false,
        )
        .unwrap();
        assert_eq!(snap.region_init_mode, RegionInitMode::EnOnly);
        assert_eq!(snap.locales.locales.len(), 1);
        assert!(snap.locales.locales.contains_key("en"));
        assert!(snap.catalog.members.len() >= 27);
        assert!(snap.catalog.cards.len() >= 900);
        assert!(snap.catalog.lives.len() >= 500);
        assert!(snap.region_reports.contains_key("gl"));
        assert!(!snap.paths.decisions.is_empty());

        if !ref_root.join("assets/db/jp").exists() {
            let jp_err = load_runtime_snapshot(
                &opts,
                DataSourceMode::SymlinkRef,
                RegionInitMode::JpOnly,
                false,
            );
            assert!(
                jp_err.is_err(),
                "JpOnly mode must fail cleanly when assets/db/jp is absent"
            );
        }

        let strict_err = load_runtime_snapshot(
            &opts,
            DataSourceMode::RealStatic,
            RegionInitMode::EnOnly,
            false,
        );
        assert!(
            strict_err.is_err(),
            "RealStatic mode must fail strictly when local workspace lacks static/ and assets/db/"
        );

        let _ = std::fs::remove_dir_all(&temp_ws);
    }
}
