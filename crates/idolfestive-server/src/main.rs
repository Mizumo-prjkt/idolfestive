use anyhow::{Context, Result};
use clap::Parser;
use idolfestive_core::{
    DataSourceMode, RegionInitMode, ResolvedPaths, RsaKeys, RuntimeConfig, RuntimeEnvironment,
    WorkspaceRuntimeStatus, inspect_workspace_runtime, read_log_tail, server_log_path,
    spawn_detached_server_process, stop_workspace_server, wait_for_spawned_daemon,
};
use idolfestive_server::{ServerOptions, run_server};
use idolfestive_userdata::{
    BAN_KIND_FULL, BAN_KIND_WARNING, CAUTION_SCENE_HOME, CAUTION_TYPE_RESTRICTION,
    CAUTION_TYPE_WARNING, IDENTIFIER_TYPE_IP, UserDataStore, parse_duration_spec,
};
use std::fs;
use std::io::{self, BufRead, Write as _};
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "idolfestive",
    about = "IdolFestive SIFAS private server with explicit data path resolution"
)]
struct Cli {
    /// Data source resolution mode: real (configured folders, default), symlink, or auto (deprecated).
    #[arg(long, env = "IDOLFESTIVE_DATA_MODE", default_value = "real")]
    data_mode: DataSourceMode,

    /// Regional backend initialization layer: all, en (GL English only), or jp (JP only).
    #[arg(long, env = "IDOLFESTIVE_REGION_MODE")]
    region_mode: Option<RegionInitMode>,

    /// Local workspace directory where writable state (userdata.db, serverdata.db, backup/) lives.
    #[arg(long, env = "IDOLFESTIVE_WORKSPACE", default_value = ".")]
    workspace_root: PathBuf,

    /// Reference repository root used by auto fallback and symlink mode.
    #[arg(long, env = "IDOLFESTIVE_REF_ROOT")]
    reference_root: Option<PathBuf>,

    /// Optional listen address override (overrides server_address in config.json).
    #[arg(long)]
    bind: Option<String>,

    /// Run full startup integrity, masterdata, asset, and memory verification then exit.
    #[arg(long)]
    check: bool,

    /// Print structured JSON report in --check, --daemon-status, --audit-apk, or --generate-keys mode.
    #[arg(long)]
    json_report: bool,

    /// Rebuild serverdata.db from masterdata and init JSONs.
    #[arg(long)]
    rebuild_assets: bool,

    /// Reset serverstate.db (scheduled tasks and active events).
    #[arg(long)]
    reset_server: bool,

    /// Explicitly allow rekeying encrypted static DBs even when reading from reference paths.
    #[arg(long)]
    allow_ref_write: bool,

    /// Generate a fresh user-owned RSA privatekey.pem + publickey.pem pair in workspace_root and exit.
    #[arg(long)]
    generate_keys: bool,

    /// RSA key size in bits for --generate-keys (1024 matches KLab in-place size; 2048 also supported).
    #[arg(long, default_value_t = 1024)]
    key_bits: usize,

    /// Set or reset the Argon2id Web Admin password in config.json and exit without starting the server.
    #[arg(long, alias = "reset-webadmin-password")]
    set_webadmin_password: bool,

    /// Username to configure with --set-webadmin-password (defaults to current username or "admin").
    #[arg(long)]
    webadmin_user: Option<String>,

    /// Read the new Web Admin password from stdin (one line) instead of interactive hidden prompt.
    #[arg(long)]
    webadmin_password_stdin: bool,

    /// Clear Web Admin credentials in config.json (locks Web Admin until configured again via CLI or GUI).
    #[arg(long)]
    disable_webadmin: bool,

    /// Ban an account by user_id in userdata.db (immediately kicks active session) and exit.
    #[arg(long)]
    ban_user: Option<i32>,

    /// Unban an account by user_id in userdata.db and exit.
    #[arg(long)]
    unban_user: Option<i32>,

    /// Kick an active session by user_id (rotates session_key without banning) and exit.
    #[arg(long)]
    kick_user: Option<i32>,

    /// Ban a client IP address in userdata.db and exit.
    #[arg(long)]
    ban_ip: Option<String>,

    /// Revoke an identifier ban (IP / device) by ban row ID and exit.
    #[arg(long)]
    unban_identifier: Option<i64>,

    /// Print active account and identifier bans from userdata.db and exit.
    #[arg(long)]
    list_bans: bool,

    /// Reason message shown in-game for --ban-user / --ban-ip / --unban-user / --kick-user.
    #[arg(long, default_value = "Violation of server rules.")]
    ban_reason: String,

    /// Popup title shown in-game for --ban-user / --ban-ip.
    #[arg(long, default_value = "Account Suspended")]
    ban_title: String,

    /// Ban duration: permanent, 30m, 1h, 24h, 7d, 30d, or seconds.
    #[arg(long, default_value = "permanent")]
    ban_duration: String,

    /// Account ban kind: full (HTTP 403 suspension) or warning (in-game caution notice).
    #[arg(long, default_value = "full")]
    ban_kind: String,

    /// Explicitly allow banning a loopback IP (127.0.0.1 / ::1) with --ban-ip.
    #[arg(long)]
    allow_loopback_ban: bool,

    /// Audit a SIFAS APK for server URL, RSA key match, Firebase IDs, and DEX telemetry endpoints, then exit.
    #[arg(long)]
    audit_apk: Option<PathBuf>,

    /// Start idolfestive detached in the background (portable non-systemd daemon) and exit once listening.
    #[arg(long)]
    daemon: bool,

    /// Gracefully stop a running idolfestive instance for this workspace and exit.
    #[arg(long)]
    daemon_stop: bool,

    /// Show running status of the idolfestive instance for this workspace (supports --json-report) and exit.
    #[arg(long)]
    daemon_status: bool,

    /// Restart the workspace idolfestive daemon cleanly and exit once listening.
    #[arg(long)]
    daemon_restart: bool,

    /// Print the recent tail of runtime_server.log for this workspace and exit.
    #[arg(long)]
    daemon_logs: bool,

    /// Internal flag used when idolfestive re-execs itself as a detached daemon worker.
    #[arg(long, hide = true)]
    daemon_worker: bool,
}

fn handle_generate_keys_cli(cli: &Cli) -> Result<bool> {
    if !cli.generate_keys {
        return Ok(false);
    }

    let workspace_root = fs::canonicalize(&cli.workspace_root)
        .unwrap_or_else(|_| cli.workspace_root.clone());
    let keys_dir = RuntimeConfig::load_existing(&workspace_root.join("config.json"))
        .ok()
        .map(|cfg| cfg.paths.keys_dir.trim().to_string())
        .filter(|raw| !raw.is_empty())
        .map(|raw| {
            let p = PathBuf::from(raw);
            if p.is_absolute() {
                p
            } else {
                workspace_root.join(p)
            }
        })
        .unwrap_or_else(|| workspace_root.clone());
    fs::create_dir_all(&keys_dir)
        .with_context(|| format!("failed to create keys directory {}", keys_dir.display()))?;
    let priv_path = keys_dir.join("privatekey.pem");
    let pub_path = keys_dir.join("publickey.pem");
    let report = RsaKeys::generate_and_save(&priv_path, &pub_path, cli.key_bits)?;

    if cli.json_report {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Generated fresh {}-bit user-owned RSA keypair:",
            report.bits
        );
        println!("  Private key:  {} (keep secret, mode 0600)", report.private_key_path.display());
        println!("  Public key:   {}", report.public_key_path.display());
        println!("  XML SHA-1:    {}", report.public_key_xml_sha1);
        if let Some(bak) = &report.private_key_backup {
            println!("  Old private key backed up to: {}", bak.display());
        }
        if let Some(bak) = &report.public_key_backup {
            println!("  Old public key backed up to:  {}", bak.display());
        }
        println!("Next step: re-patch your LLAS APK once with 'Embed server publickey.pem' enabled, and copy the same privatekey.pem + publickey.pem to Termux if you run servers on multiple devices.");
    }
    Ok(true)
}

fn handle_daemon_cli(cli: &Cli) -> Result<bool> {
    if !(cli.daemon || cli.daemon_stop || cli.daemon_status || cli.daemon_restart || cli.daemon_logs)
    {
        return Ok(false);
    }

    let workspace_root = fs::canonicalize(&cli.workspace_root)
        .unwrap_or_else(|_| cli.workspace_root.clone());

    if cli.daemon_logs {
        let log_path = server_log_path(&workspace_root);
        let lines = read_log_tail(&log_path, 80);
        if lines.is_empty() {
            println!("No server log entries found at {}", log_path.display());
        } else {
            for line in lines {
                println!("{}", line);
            }
        }
        return Ok(true);
    }

    if cli.daemon_status {
        let env = RuntimeEnvironment::detect();
        match inspect_workspace_runtime(&workspace_root) {
            WorkspaceRuntimeStatus::Running { info, listening } => {
                if cli.json_report {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "status": if listening { "running" } else { "starting" },
                            "listening": listening,
                            "environment": env.label(),
                            "runtime": info,
                        }))?
                    );
                } else {
                    println!(
                        "idolfestive is {} (PID {}, mode={}, bind={})",
                        if listening { "RUNNING" } else { "STARTING" },
                        info.pid,
                        info.mode,
                        info.bind_address
                    );
                    println!("  Data mode:   {} (region={})", info.data_mode, info.region_mode);
                    println!("  Environment: {}", env.label());
                    println!("  Log file:    {}", info.log_file);
                }
            }
            WorkspaceRuntimeStatus::Stopped { cleaned_stale } => {
                if cli.json_report {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "status": "stopped",
                            "listening": false,
                            "cleaned_stale": cleaned_stale,
                            "environment": env.label(),
                        }))?
                    );
                } else if cleaned_stale {
                    println!(
                        "idolfestive is STOPPED (cleaned stale runtime metadata in {}).",
                        workspace_root.display()
                    );
                } else {
                    println!("idolfestive is STOPPED.");
                }
            }
        }
        return Ok(true);
    }

    if cli.daemon_stop {
        match stop_workspace_server(&workspace_root, std::time::Duration::from_secs(10))? {
            Some(info) => {
                println!(
                    "Stopped idolfestive (PID {}, mode={}, bind={}).",
                    info.pid, info.mode, info.bind_address
                );
            }
            None => {
                println!("No running idolfestive server found for {}.", workspace_root.display());
            }
        }
        return Ok(true);
    }

    if cli.daemon_restart {
        if let Some(prev) =
            stop_workspace_server(&workspace_root, std::time::Duration::from_secs(10))?
        {
            println!("Stopped previous idolfestive instance (PID {}).", prev.pid);
        }
    } else if let WorkspaceRuntimeStatus::Running { info, listening } =
        inspect_workspace_runtime(&workspace_root)
    {
        println!(
            "idolfestive is already {} (PID {}, mode={}, bind={}). Use --daemon-restart or --daemon-stop.",
            if listening { "running" } else { "starting" },
            info.pid,
            info.mode,
            info.bind_address
        );
        return Ok(true);
    }

    let cfg_path = workspace_root.join("config.json");
    let cfg = if cfg_path.exists() {
        RuntimeConfig::load_or_create(&cfg_path)?
    } else {
        RuntimeConfig::default()
    };
    let bind_addr_str = cli
        .bind
        .clone()
        .unwrap_or_else(|| cfg.server_address.clone());
    let region_mode = cli.region_mode.unwrap_or(cfg.region_init_mode);
    let exe = std::env::current_exe().context("failed locating current idolfestive executable")?;

    let (mut child, log_path) = spawn_detached_server_process(
        &exe,
        &workspace_root,
        cli.reference_root.as_deref(),
        cli.data_mode,
        region_mode,
        &bind_addr_str,
    )?;

    let info = wait_for_spawned_daemon(
        &mut child,
        &workspace_root,
        &bind_addr_str,
        cli.data_mode,
        region_mode,
        &log_path,
        std::time::Duration::from_secs(45),
    )?;
    drop(child);

    println!("idolfestive daemon started (PID {})", info.pid);
    println!("  Listen:  http://{}", info.bind_address);
    println!("  WebUI:   http://{}/webui/admin/", info.bind_address);
    println!("  Log:     {}", info.log_file);
    Ok(true)
}

fn handle_audit_apk_cli(cli: &Cli) -> Result<bool> {
    let Some(apk_path) = cli.audit_apk.as_ref() else {
        return Ok(false);
    };
    let pub_pem = ResolvedPaths::resolve(
        &cli.workspace_root,
        cli.reference_root.as_deref(),
        cli.data_mode,
    )
    .ok()
    .map(|p| p.public_key_pem.canonical_path);
    let report = idolfestive_clientdb::inspect_apk(apk_path, pub_pem.as_deref())?;
    if cli.json_report {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let audit = &report.security_audit;
        println!("APK Security Audit: {}", report.apk_path.display());
        println!("  Region / Metadata: {} (IL2CPP v{})", report.detected_region, report.metadata_version);
        println!("  Server endpoint:   {}", report.current_server_url);
        println!("  RSA key match:     {:?}", report.server_rsa_matches);
        println!("  Telemetry posture: {}", audit.overall_posture);
        println!("  Cleartext HTTP:    {}", audit.cleartext_traffic_enabled);
        println!("  Stock KLab FB IDs: {}", audit.stock_klab_firebase_ids_intact);
        println!(
            "  DEX endpoints:     {} redirected local, {} third-party",
            audit.redirected_telemetry_count, audit.third_party_telemetry_count
        );
        for f in &audit.findings {
            println!("    [{}] {} -> {}", f.status, f.category, f.endpoint);
        }
    }
    Ok(true)
}

fn handle_moderation_cli(cli: &Cli) -> Result<bool> {
    let any_mod = cli.ban_user.is_some()
        || cli.unban_user.is_some()
        || cli.kick_user.is_some()
        || cli.ban_ip.is_some()
        || cli.unban_identifier.is_some()
        || cli.list_bans;
    if !any_mod {
        return Ok(false);
    }

    let db_path = cli.workspace_root.join("userdata.db");
    let store = UserDataStore::open(&db_path)?;

    if let Some(uid) = cli.ban_user {
        let duration = parse_duration_spec(&cli.ban_duration)?;
        let kind = if cli.ban_kind.eq_ignore_ascii_case("warning") {
            BAN_KIND_WARNING
        } else {
            BAN_KIND_FULL
        };
        let ctype = if kind == BAN_KIND_WARNING {
            CAUTION_TYPE_WARNING
        } else {
            CAUTION_TYPE_RESTRICTION
        };
        let ban = store.ban_account(
            uid,
            kind,
            ctype,
            CAUTION_SCENE_HOME,
            &cli.ban_title,
            &cli.ban_reason,
            duration,
            "cli",
        )?;
        println!(
            "Created {} ban #{} for account #{} (expires: {}). Reason: {}",
            ban.ban_kind,
            ban.ban_id,
            ban.user_id,
            ban.format_expiry_utc(),
            ban.reason
        );
    }

    if let Some(uid) = cli.unban_user {
        let revoked = store.unban_account(uid, "cli", &cli.ban_reason)?;
        println!("Revoked {} active ban(s) for account #{}.", revoked, uid);
    }

    if let Some(uid) = cli.kick_user {
        if store.kick_account_session(uid, "cli", &cli.ban_reason)? {
            println!("Rotated session_key for account #{} (active client will reboot on next RPC).", uid);
        } else {
            println!("Account #{} has no active auth record.", uid);
        }
    }

    if let Some(ref ip) = cli.ban_ip {
        let duration = parse_duration_spec(&cli.ban_duration)?;
        let ban = store.ban_identifier(
            IDENTIFIER_TYPE_IP,
            ip,
            &cli.ban_title,
            &cli.ban_reason,
            duration,
            "cli",
            cli.allow_loopback_ban,
        )?;
        println!(
            "Created IP ban #{} for {} (expires: {}). Reason: {}",
            ban.id,
            ban.target_value,
            ban.format_expiry_utc(),
            ban.reason
        );
    }

    if let Some(id) = cli.unban_identifier {
        if store.unban_identifier(id, "cli")? {
            println!("Revoked identifier ban #{}.", id);
        } else {
            println!("No active identifier ban found for #{}.", id);
        }
    }

    if cli.list_bans {
        let acct_bans = store.list_account_bans(None, true, 100)?;
        let ident_bans = store.list_identifier_bans(true, 100)?;
        println!("Active account bans ({}):", acct_bans.len());
        for b in acct_bans {
            println!(
                "  #{} user={} kind={} expires={} by={} title='{}' reason='{}'",
                b.ban_id,
                b.user_id,
                b.ban_kind,
                b.format_expiry_utc(),
                b.created_by,
                b.title,
                b.reason
            );
        }
        println!("Active identifier bans ({}):", ident_bans.len());
        for b in ident_bans {
            println!(
                "  #{} type={} target={} expires={} by={} reason='{}'",
                b.id,
                b.target_type,
                b.target_value,
                b.format_expiry_utc(),
                b.created_by,
                b.reason
            );
        }
    }

    Ok(true)
}

fn read_secret_line(prompt: &str) -> Result<String> {
    print!("{}", prompt);
    io::stdout().flush()?;

    #[cfg(unix)]
    let echoed_off = std::process::Command::new("stty")
        .arg("-echo")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let mut line = String::new();
    let read_res = io::stdin().lock().read_line(&mut line);

    #[cfg(unix)]
    if echoed_off {
        let _ = std::process::Command::new("stty").arg("echo").status();
        println!();
    }

    read_res?;
    Ok(line.trim_end_matches(&['\r', '\n'][..]).to_string())
}

fn handle_webadmin_cli(cli: &Cli) -> Result<bool> {
    if !cli.set_webadmin_password && !cli.disable_webadmin {
        return Ok(false);
    }

    let config_path = cli.workspace_root.join("config.json");
    let mut cfg = RuntimeConfig::load_or_create(&config_path)?;

    if cli.disable_webadmin {
        cfg.clear_web_admin_credentials();
        cfg.save(&config_path)?;
        println!(
            "Cleared Web Admin credentials in {}. Web Admin is now locked until re-configured via CLI or desktop GUI.",
            config_path.display()
        );
        return Ok(true);
    }

    let username = cli
        .webadmin_user
        .clone()
        .unwrap_or_else(|| cfg.effective_admin_username().to_string());

    let password = if cli.webadmin_password_stdin {
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line)?;
        line.trim_end_matches(&['\r', '\n'][..]).to_string()
    } else {
        let first = read_secret_line(&format!("New Web Admin password for '{}': ", username))?;
        let confirm = read_secret_line("Confirm Web Admin password: ")?;
        if first != confirm {
            anyhow::bail!("Passwords did not match. No changes were written.");
        }
        first
    };

    cfg.set_web_admin_credentials(&username, &password)?;
    cfg.save(&config_path)?;
    println!(
        "Saved Argon2id Web Admin credentials for user '{}' in {}.",
        cfg.effective_admin_username(),
        config_path.display()
    );
    Ok(true)
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    let cli = Cli::parse();
    if handle_generate_keys_cli(&cli)? {
        return Ok(());
    }
    if handle_daemon_cli(&cli)? {
        return Ok(());
    }
    if handle_webadmin_cli(&cli)? {
        return Ok(());
    }
    if handle_moderation_cli(&cli)? {
        return Ok(());
    }
    if handle_audit_apk_cli(&cli)? {
        return Ok(());
    }

    run_server(ServerOptions {
        data_mode: cli.data_mode,
        region_mode: cli.region_mode,
        workspace_root: cli.workspace_root,
        reference_root: cli.reference_root,
        bind: cli.bind,
        check: cli.check,
        json_report: cli.json_report,
        rebuild_assets: cli.rebuild_assets,
        reset_server: cli.reset_server,
        allow_ref_write: cli.allow_ref_write,
        daemon_worker: cli.daemon_worker,
        external_shutdown: None,
        state_slot: None,
    })
    .await
}
