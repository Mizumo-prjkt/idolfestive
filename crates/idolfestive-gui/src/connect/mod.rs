use crate::app_state::LoadStatus;
use crate::logs::{LogSource, RuntimeLogHub};
use crate::pill::Pill;
use idolfestive_clientdb::{
    ApkBaseKind, ApkPatchReport, ApkPatchRequest, HostSigningTools, build_bridge_config_json,
    detect_billing_overlay_dex, detect_rust_bridge_artifacts, detect_rust_main_shim,
    discover_workspace_apks, inspect_apk_with_workspace, patch_apk,
};
use idolfestive_core::{
    AdbSnapshot, AuthorizedClientsStore, ControlIdentity, ControlScope, DiscoveredApkClient,
    LanPairGrantPayload, ResolvedPaths, RuntimeConfig, RsaKeys, adb_install_apk, add_reverse_rule,
    authorized_clients_path, compute_pairing_sas, control_identity_path, decode_public_key,
    detect_local_lan_ipv4, inspect_adb, perform_lan_handshake_pair_to_apk, probe_tcp_listening,
    sniff_wlan_apk_clients,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    radio::RadioGroup,
    scroll::ScrollableElement as _,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString,
    Styled as _, Subscription, Task, Window, div,
};
use std::time::Duration;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone)]
pub enum ConnectEvent {
    ConfigSaved {
        config: RuntimeConfig,
        restart_server: bool,
        start_server: bool,
    },
    OpenSettings,
    OpenApkPatcher,
    OpenAdb,
}

struct EasySetupOutcome {
    report: ApkPatchReport,
    adb_available: bool,
    installed: Option<Result<String, String>>,
    reverse: Option<Result<String, String>>,
}

pub struct ConnectPanel {
    workspace_root: PathBuf,
    logs: Arc<RuntimeLogHub>,
    config: Option<RuntimeConfig>,
    paths: Option<Arc<ResolvedPaths>>,
    loaded: bool,
    load_error: Option<String>,
    lan_ip: Option<String>,
    server_listening: bool,
    adb: Option<AdbSnapshot>,
    // Pairing (IdolFestive phone app <-> desktop server)
    authorized_clients: AuthorizedClientsStore,
    discovered_apks: Vec<DiscoveredApkClient>,
    find_busy: bool,
    pair_busy: bool,
    pair_status: Option<(bool, String)>,
    pair_active_sas: Option<String>,
    paired_summary: Option<String>,
    find_task: Option<Task<()>>,
    pair_task: Option<Task<()>>,
    scope_read_only: bool,
    // One-click game APK setup
    source_apk: Option<PathBuf>,
    output_apk: PathBuf,
    key_pair_ready: bool,
    bridge_ready: bool,
    billing_ready: bool,
    tools: HostSigningTools,
    server_apk_path: Option<PathBuf>,
    apk_busy: bool,
    apk_status: Option<(bool, String)>,
    apk_worker: Option<Task<()>>,
    picker_task: Option<Task<()>>,
    probe_task: Option<Task<()>>,
    show_advanced: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ConnectEvent> for ConnectPanel {}

impl ConnectPanel {
    pub fn new(
        workspace_root: PathBuf,
        logs: Arc<RuntimeLogHub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self {
            workspace_root: workspace_root.clone(),
            logs,
            config: None,
            paths: None,
            loaded: false,
            load_error: None,
            lan_ip: detect_local_lan_ipv4(),
            server_listening: false,
            adb: None,
            authorized_clients: AuthorizedClientsStore::default(),
            discovered_apks: Vec::new(),
            find_busy: false,
            pair_busy: false,
            pair_status: None,
            pair_active_sas: None,
            paired_summary: None,
            find_task: None,
            pair_task: None,
            scope_read_only: false,
            source_apk: None,
            output_apk: workspace_root.join("backup/LLAS_patched.apk"),
            key_pair_ready: false,
            bridge_ready: false,
            billing_ready: false,
            tools: HostSigningTools::detect(),
            server_apk_path: find_built_server_apk(&workspace_root),
            apk_busy: false,
            apk_status: None,
            apk_worker: None,
            picker_task: None,
            probe_task: None,
            show_advanced: false,
            _subscriptions: Vec::new(),
        };
        panel.refresh_details();
        panel.spawn_ambient_probe(window, cx);
        panel
    }

    pub fn set_status(&mut self, status: &LoadStatus, cx: &mut Context<Self>) {
        match status {
            LoadStatus::Loading { .. } => {}
            LoadStatus::Loaded(snapshot) => {
                self.loaded = true;
                self.load_error = None;
                self.workspace_root = snapshot.paths.workspace_root.clone();
                self.config = Some(snapshot.config.clone());
                self.paths = Some(snapshot.paths.clone());
                self.refresh_details();
            }
            LoadStatus::Failed { message, .. } => {
                self.load_error = Some(message.clone());
            }
        }
        cx.notify();
    }

    fn refresh_details(&mut self) {
        self.lan_ip = detect_local_lan_ipv4();
        self.tools = HostSigningTools::detect();
        let (bridge, unpack) = detect_rust_bridge_artifacts(&self.workspace_root);
        let main_shim = detect_rust_main_shim(&self.workspace_root);
        self.bridge_ready = bridge.is_some() && (unpack.is_some() || main_shim.is_some());
        self.billing_ready = self.bridge_ready && detect_billing_overlay_dex(&self.workspace_root).is_some();
        self.key_pair_ready = self.workspace_root.join("privatekey.pem").is_file()
            && self.workspace_root.join("publickey.pem").is_file();
        self.authorized_clients =
            AuthorizedClientsStore::load(&authorized_clients_path(&self.workspace_root))
                .unwrap_or_default();
        self.server_apk_path = find_built_server_apk(&self.workspace_root);
        if self.source_apk.as_ref().is_none_or(|p| !p.is_file()) {
            self.source_apk = pick_default_source_apk(&self.workspace_root);
        }
        if let Some(src) = self.source_apk.clone() {
            let suggested = suggest_easy_output_apk(&self.workspace_root, &src);
            if self.output_apk == self.workspace_root.join("backup/LLAS_patched.apk")
                || self.output_apk == src
            {
                self.output_apk = suggested;
            }
        }
    }

    fn spawn_ambient_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut tick: u64 = 0;
            loop {
                let Some((target, _ws)) = this
                    .update(cx, |this, _| {
                        let addr = this
                            .config
                            .as_ref()
                            .map(|c| c.server_address.clone())
                            .unwrap_or_else(|| "0.0.0.0:8080".to_string());
                        let host_port = addr.replacen("0.0.0.0", "127.0.0.1", 1);
                        (host_port, this.workspace_root.clone())
                    })
                    .ok()
                else {
                    break;
                };
                let listening = cx
                    .background_spawn(async move { probe_tcp_listening(&target) })
                    .await;
                let adb_snapshot = if tick % 4 == 0 {
                    let serial = this
                        .update(cx, |this, _| {
                            this.adb
                                .as_ref()
                                .and_then(|s| s.active_serial.clone())
                                .or_else(|| {
                                    this.adb.as_ref().and_then(|s| {
                                        s.devices
                                            .iter()
                                            .find(|d| d.is_online())
                                            .map(|d| d.serial.clone())
                                    })
                                })
                        })
                        .ok()
                        .flatten();
                    Some(
                        cx.background_spawn(async move { inspect_adb(serial.as_deref()) })
                            .await,
                    )
                } else {
                    None
                };
                let alive = this
                    .update(cx, |this, cx| {
                        let changed = this.server_listening != listening;
                        this.server_listening = listening;
                        if let Some(snap) = adb_snapshot {
                            this.adb = Some(snap);
                        }
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                tick = tick.wrapping_add(1);
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
            }
        });
        // Keep the ambient task alive on the panel for the lifetime of the entity.
        self.probe_task = Some(task);
    }

    fn control_port(&self) -> u16 {
        let raw = self
            .config
            .as_ref()
            .map(|c| c.control_rpc_address.as_str())
            .unwrap_or("0.0.0.0:8081");
        raw.trim()
            .parse::<SocketAddr>()
            .ok()
            .map(|a| a.port())
            .filter(|p| *p > 0)
            .unwrap_or(8081)
    }

    fn server_port(&self) -> u16 {
        let raw = self
            .config
            .as_ref()
            .map(|c| c.server_address.as_str())
            .unwrap_or("0.0.0.0:8080");
        raw.trim()
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .filter(|p| *p > 0)
            .unwrap_or(8080)
    }

    fn active_adb_serial(&self) -> Option<String> {
        let snap = self.adb.as_ref()?;
        if !snap.adb_available {
            return None;
        }
        snap.devices
            .iter()
            .find(|d| d.is_online())
            .map(|d| d.serial.clone())
    }

    fn control_rpc_wlan_ready(&self) -> bool {
        self.config.as_ref().is_some_and(|cfg| {
            if !cfg.control_rpc_enabled {
                return false;
            }
            cfg.control_rpc_address
                .trim()
                .parse::<SocketAddr>()
                .map(|a| !a.ip().is_loopback())
                .unwrap_or(false)
        })
    }

    fn save_easy_config(&mut self, for_game: bool) -> Result<(RuntimeConfig, bool), String> {
        let cfg_path = self.workspace_root.join("config.json");
        let mut cfg = RuntimeConfig::load_existing(&cfg_path)
            .ok()
            .or_else(|| self.config.clone())
            .unwrap_or_default();
        let before_rpc_enabled = cfg.control_rpc_enabled;
        let before_rpc_addr = cfg.control_rpc_address.clone();
        let before_server_addr = cfg.server_address.clone();
        let before_cdn = cfg.cdn_server.clone();
        let before_cap = cfg.cdn_partial_file_capability.clone();
        let before_auto_rev = cfg.adb.auto_reverse_on_start;

        cfg.control_rpc_enabled = true;
        let rpc_is_loopback = cfg
            .control_rpc_address
            .trim()
            .parse::<SocketAddr>()
            .map(|a| a.ip().is_loopback())
            .unwrap_or(true);
        if rpc_is_loopback || cfg.control_rpc_address.trim().is_empty() {
            cfg.control_rpc_address = "0.0.0.0:8081".to_string();
        }
        let server_is_loopback = cfg
            .server_address
            .trim()
            .parse::<SocketAddr>()
            .map(|a| a.ip().is_loopback())
            .unwrap_or(true);
        if server_is_loopback || cfg.server_address.trim().is_empty() {
            cfg.server_address = "0.0.0.0:8080".to_string();
        }
        cfg.adb.auto_reverse_on_start = true;
        if for_game {
            cfg.cdn_server = "idolfestive".to_string();
            cfg.cdn_partial_file_capability = "mapped_file".to_string();
        }
        let changed = before_rpc_enabled != cfg.control_rpc_enabled
            || before_rpc_addr != cfg.control_rpc_address
            || before_server_addr != cfg.server_address
            || before_cdn != cfg.cdn_server
            || before_cap != cfg.cdn_partial_file_capability
            || before_auto_rev != cfg.adb.auto_reverse_on_start;
        if changed {
            cfg.save(&cfg_path)
                .map_err(|err| format!("Could not save config.json: {}", err))?;
        }
        self.config = Some(cfg.clone());
        Ok((cfg, changed))
    }

    fn apply_config_and_server_action(&mut self, cfg: RuntimeConfig, changed: bool, cx: &mut Context<Self>) {
        let restart_server = changed && self.server_listening;
        let start_server = !self.server_listening;
        cx.emit(ConnectEvent::ConfigSaved {
            config: cfg,
            restart_server,
            start_server,
        });
        if restart_server {
            self.pair_status = Some((
                false,
                "Restarting the server so your phone can connect. This takes a few seconds.".to_string(),
            ));
        }
    }

    fn find_and_pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_busy || self.pair_busy || self.apk_busy {
            return;
        }
        let (cfg, changed) = match self.save_easy_config(false) {
            Ok(v) => v,
            Err(err) => {
                self.pair_status = Some((true, err));
                cx.notify();
                return;
            }
        };
        self.apply_config_and_server_action(cfg, changed, cx);
        self.paired_summary = None;
        self.pair_status = Some((
            false,
            "Looking for the IdolFestive app on your Wi-Fi network...".to_string(),
        ));
        self.pair_active_sas = None;
        self.discovered_apks.clear();
        self.find_busy = true;
        cx.notify();

        let logs = self.logs.clone();
        logs.info(
            LogSource::Gui,
            "Quick Connect: scanning WLAN for IdolFestive phone app",
        );

        self.find_task = Some(cx.spawn_in(window, async move |this, cx| {
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut done = false;
            while Instant::now() < deadline && !done {
                let list = cx
                    .background_spawn(async move {
                        sniff_wlan_apk_clients(Duration::from_millis(1200))
                    })
                    .await
                    .unwrap_or_default();
                let updated = this.update_in(cx, |this, window, cx| {
                    if !this.find_busy {
                        return true;
                    }
                    this.discovered_apks = list.clone();
                    this.lan_ip = detect_local_lan_ipv4().or_else(|| this.lan_ip.clone());
                    if list.len() == 1 && !this.pair_busy {
                        let apk = list[0].clone();
                        this.find_busy = false;
                        this.pair_status = Some((
                            false,
                            format!("Found {}. Starting secure pairing...", apk.device_name),
                        ));
                        this.start_pair_with_device(apk, window, cx);
                        cx.notify();
                        return true;
                    } else if list.len() > 1 {
                        this.find_busy = false;
                        this.pair_status = Some((
                            false,
                            format!(
                                "Found {} phones on Wi-Fi. Tap your phone below to pair it.",
                                list.len()
                            ),
                        ));
                        cx.notify();
                        return true;
                    }
                    cx.notify();
                    false
                });
                done = updated.unwrap_or(true);
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
            }
            if !done {
                let _ = this.update_in(cx, |this, _window, cx| {
                    if this.find_busy {
                        this.find_busy = false;
                        this.pair_status = Some((
                            true,
                            "No phone found. Make sure the phone is on the same Wi-Fi, open the IdolFestive app, and keep it on the Phone or Client screen.".to_string(),
                        ));
                        cx.notify();
                    }
                });
            }
        }));
    }

    fn pair_with_discovered(&mut self, apk: DiscoveredApkClient, window: &mut Window, cx: &mut Context<Self>) {
        if self.pair_busy {
            return;
        }
        self.find_busy = false;
        self.start_pair_with_device(apk, window, cx);
    }

    fn start_pair_with_device(
        &mut self,
        apk: DiscoveredApkClient,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pair_busy {
            return;
        }
        let ws = self.workspace_root.clone();
        let scope = if self.scope_read_only {
            ControlScope::ReadOnly
        } else {
            ControlScope::Admin
        };
        let control_port = self.control_port();
        let host_hint = self
            .lan_ip
            .clone()
            .or_else(detect_local_lan_ipv4)
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let auth_path = authorized_clients_path(&ws);
        let id_path = control_identity_path(&ws);
        let logs = self.logs.clone();
        let device_name = apk.device_name.clone();
        let device_ip = apk.ip.clone();

        self.pair_busy = true;
        self.pair_active_sas = None;
        self.pair_status = Some((
            false,
            format!(
                "Sending encrypted pairing request to {} ({}). Watch your phone for a 6 digit code.",
                device_name, device_ip
            ),
        ));
        cx.notify();

        self.pair_task = Some(cx.spawn_in(window, async move |this, cx| {
            let apk_for_prepare = apk.clone();
            let auth_path_prepare = auth_path.clone();
            let host_prepare = host_hint.clone();
            let prepared = cx
                .background_spawn(async move {
                    let server_id = ControlIdentity::load_or_create(&id_path)?;
                    let mut store =
                        AuthorizedClientsStore::load(&auth_path_prepare).unwrap_or_default();
                    store.clients.retain(|c| c.public_key != apk_for_prepare.public_key);
                    let entry = store.authorize_client(
                        &apk_for_prepare.device_name,
                        &apk_for_prepare.public_key,
                        scope,
                    )?;
                    let server_pub_bytes = server_id.public_key_bytes()?;
                    let apk_pub_bytes = decode_public_key(&apk_for_prepare.public_key)?;
                    let psk_bytes = entry.psk_bytes()?;
                    let sas_code = compute_pairing_sas(&server_pub_bytes, &apk_pub_bytes, &psk_bytes);
                    let grant = LanPairGrantPayload {
                        server_label: format!("IdolFestive ({})", host_prepare),
                        server_pubkey: server_id.public_key.clone(),
                        server_fingerprint: server_id.fingerprint.clone(),
                        server_host: host_prepare.clone(),
                        control_port,
                        psk_b64: entry.psk_b64.clone(),
                        scope,
                        sas_code: sas_code.clone(),
                    };
                    Ok::<_, anyhow::Error>((server_id, store, grant, sas_code))
                })
                .await;

            let (server_id, store, grant, sas_code) = match prepared {
                Ok(v) => v,
                Err(err) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.pair_busy = false;
                        this.pair_active_sas = None;
                        this.pair_status = Some((true, format!("Pairing setup failed: {}", err)));
                        window.push_notification(
                            Notification::error(err.to_string()).title("Pairing failed"),
                            cx,
                        );
                        cx.notify();
                    });
                    return;
                }
            };

            let _ = this.update_in(cx, |this, _window, cx| {
                this.pair_active_sas = Some(sas_code.clone());
                this.pair_status = Some((
                    false,
                    format!(
                        "Confirm code {} on your phone and tap Trust & Accept.",
                        sas_code
                    ),
                ));
                cx.notify();
            });

            let apk_for_hs = apk.clone();
            let auth_path_done = auth_path.clone();
            let device_name_done = device_name.clone();
            let host_done = host_hint.clone();
            let res = cx
                .background_spawn(async move {
                    let ack = perform_lan_handshake_pair_to_apk(
                        &server_id,
                        &apk_for_hs,
                        &grant,
                        Duration::from_secs(5),
                        Duration::from_secs(45),
                    )?;
                    if ack.accepted {
                        store.save(&auth_path_done)?;
                        Ok::<_, anyhow::Error>((true, ack.message))
                    } else {
                        Ok((false, ack.message))
                    }
                })
                .await;

            let _ = this.update_in(cx, |this, window, cx| {
                this.pair_busy = false;
                this.pair_active_sas = None;
                match res {
                    Ok((true, _)) => {
                        this.authorized_clients =
                            AuthorizedClientsStore::load(&authorized_clients_path(&this.workspace_root))
                                .unwrap_or_default();
                        this.discovered_apks.clear();
                        this.find_busy = false;
                        this.paired_summary = Some(format!("{} ({})", device_name_done, host_done));
                        let msg = format!(
                            "Paired with '{}'. The phone can now control this desktop server securely from any network address.",
                            device_name_done
                        );
                        this.pair_status = Some((false, msg.clone()));
                        logs.info(LogSource::Gui, format!("Quick Connect: {}", msg));
                        window.push_notification(
                            Notification::success(msg).title("Phone connected"),
                            cx,
                        );
                    }
                    Ok((false, message)) => {
                        this.pair_status = Some((
                            true,
                            format!("Pairing was declined on the phone: {}", message),
                        ));
                    }
                    Err(err) => {
                        this.pair_status = Some((
                            true,
                            format!(
                                "Could not finish pairing: {}. Keep the IdolFestive app open in Client mode on the same Wi-Fi and try again.",
                                err
                            ),
                        ));
                        window.push_notification(
                            Notification::error(err.to_string()).title("Pairing failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn browse_source_apk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial_dir = self
            .source_apk
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.workspace_root.clone());
        let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select stock SIFAS APK".into()),
        });
        self.picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = prompt_rx.await
                && let Some(path) = paths.pop()
            {
                let _ = this.update_in(cx, |this, _window, cx| {
                    this.source_apk = Some(path.clone());
                    this.output_apk = suggest_easy_output_apk(&this.workspace_root, &path);
                    this.apk_status = None;
                    cx.notify();
                });
            }
        }));
        let _ = initial_dir;
    }

    fn install_idolfestive_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.apk_busy {
            return;
        }
        let Some(apk_path) = self.server_apk_path.clone() else {
            self.apk_status = Some((
                true,
                "IdolFestive phone app APK not found in dist/android/. Build it with scripts/idolfestive_build.py android-server-apk or install it another way.".to_string(),
            ));
            cx.notify();
            return;
        };
        let serial = self.active_adb_serial();
        if serial.is_none() {
            self.apk_status = Some((
                true,
                "Connect the phone with a USB cable and enable USB debugging first. Or install the APK manually.".to_string(),
            ));
            cx.notify();
            return;
        }
        self.apk_busy = true;
        self.apk_status = Some((
            false,
            "Installing IdolFestive app on your phone via USB...".to_string(),
        ));
        cx.notify();
        let logs = self.logs.clone();
        self.apk_worker = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move { adb_install_apk(serial.as_deref(), &apk_path) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.apk_busy = false;
                match res {
                    Ok(out) => {
                        let msg = if out.trim().is_empty() {
                            "Installed IdolFestive app on your phone.".to_string()
                        } else {
                            format!("Installed IdolFestive app on your phone ({})", out.trim())
                        };
                        this.apk_status = Some((false, msg.clone()));
                        logs.info(LogSource::Adb, msg.clone());
                        window.push_notification(
                            Notification::success(msg).title("IdolFestive app installed"),
                            cx,
                        );
                    }
                    Err(err) => {
                        this.apk_status = Some((
                            true,
                            format!("Could not install the app over USB: {}", err),
                        ));
                        window.push_notification(
                            Notification::error(err.to_string()).title("Install failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn run_easy_game_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.apk_busy || self.find_busy || self.pair_busy {
            return;
        }
        let Some(src) = self.source_apk.clone() else {
            self.apk_status = Some((
                true,
                "Choose your stock SIFAS APK first (download it from APKPure yourself).".to_string(),
            ));
            cx.notify();
            return;
        };
        if !src.is_file() {
            self.apk_status = Some((true, format!("APK file not found: {}", src.display())));
            cx.notify();
            return;
        }
        let tools = HostSigningTools::detect();
        if tools.zipalign.is_none() || tools.apksigner.is_none() || tools.keytool.is_none() {
            self.apk_status = Some((
                true,
                "Android signing tools (zipalign, apksigner, keytool) are missing. Install Android build-tools or open APK Patcher for details."
                    .to_string(),
            ));
            cx.notify();
            return;
        }
        let (cfg, changed) = match self.save_easy_config(true) {
            Ok(v) => v,
            Err(err) => {
                self.apk_status = Some((true, err));
                cx.notify();
                return;
            }
        };
        self.apply_config_and_server_action(cfg, changed, cx);
        self.refresh_details();

        let ws = self.workspace_root.clone();
        let mut output = self.output_apk.clone();
        if output == src {
            output = suggest_easy_output_apk(&ws, &src);
        }
        let lan_ip = self.lan_ip.clone().or_else(detect_local_lan_ipv4);
        let port = self.server_port();
        let serial_hint = self.active_adb_serial();
        let tools_clone = HostSigningTools::detect();
        let logs = self.logs.clone();

        self.apk_busy = true;
        self.apk_status = Some((
            false,
            "Preparing keys and building your patched APK. This can take up to a minute...".to_string(),
        ));
        cx.notify();
        logs.info(
            LogSource::Gui,
            format!(
                "Quick Connect: one-click game APK setup from {}",
                src.display()
            ),
        );

        self.apk_worker = Some(cx.spawn_in(window, async move |this, cx| {
            let src_bg = src.clone();
            let ws_bg = ws.clone();
            let out_bg = output.clone();
            let serial_bg = serial_hint.clone();
            let res = cx
                .background_spawn(async move {
                    let priv_path = ws_bg.join("privatekey.pem");
                    let pub_path = ws_bg.join("publickey.pem");
                    if !priv_path.is_file() || !pub_path.is_file() {
                        RsaKeys::generate_and_save(&priv_path, &pub_path, 1024)?;
                    }
                    let inspection = inspect_apk_with_workspace(&src_bg, Some(&pub_path), Some(&ws_bg))?;
                    let (bridge_so, unpack_so) = detect_rust_bridge_artifacts(&ws_bg);
                    let main_shim_so = detect_rust_main_shim(&ws_bg);
                    let billing_dex = detect_billing_overlay_dex(&ws_bg);
                    let use_bridge = if inspection.structure.has_unity_bridge_dex_hook {
                        bridge_so.is_some() && unpack_so.is_some()
                    } else {
                        bridge_so.is_some() && main_shim_so.is_some()
                    };
                    let url_local = format!("http://127.0.0.1:{}", port);
                    let urls = if let Some(ip) = lan_ip.as_deref() {
                        format!("{}, http://{}:{}", url_local, ip, port)
                    } else {
                        url_local.clone()
                    };
                    let apply_stock_delta = inspection.structure.eos_crash_patch_status == "stock_delta_ready"
                        || matches!(inspection.structure.base_kind, ApkBaseKind::StockOfficial) && inspection.structure.matched_stock_delta_path.is_some();
                    let req = ApkPatchRequest {
                        source_apk: src_bg.clone(),
                        output_apk: out_bg.clone(),
                        workspace_root: ws_bg.clone(),
                        new_server_url: urls.clone(),
                        server_public_key_pem: Some(pub_path),
                        replace_rsa_key: true,
                        strip_embedded_server_zip: inspection.has_embedded_server_zip || use_bridge,
                        strip_stock_incompatible_libs: inspection.structure.has_armeabi_v7a
                            || !inspection.structure.firebase_cpp_libs.is_empty(),
                        apply_stock_delta,
                        redirect_telemetry_to_server: true,
                        inject_rust_bridge: use_bridge,
                        bridge_lib_so: bridge_so,
                        unpack_lib_so: unpack_so,
                        main_shim_so,
                        bridge_config_json: if use_bridge {
                            Some(build_bridge_config_json(&urls))
                        } else {
                            None
                        },
                        inject_billing_overlay: use_bridge && billing_dex.is_some(),
                        billing_overlay_dex: billing_dex,
                    };
                    let report = patch_apk(&req)?;

                    let adb_snap = inspect_adb(serial_bg.as_deref());
                    let adb_available = adb_snap.adb_available;
                    let serial = serial_bg.or_else(|| {
                        adb_snap
                            .devices
                            .iter()
                            .find(|d| d.is_online())
                            .map(|d| d.serial.clone())
                    });
                    let mut installed = None;
                    let mut reverse = None;
                    if let Some(serial) = serial {
                        let install_res = if tools_clone.adb.is_some() {
                            Some(adb_install_apk(Some(&serial), &out_bg))
                        } else {
                            None
                        };
                        installed = Some(match install_res {
                            Some(Ok(out)) => Ok(out),
                            Some(Err(err)) => Err(err.to_string()),
                            None => Err("adb binary not found".to_string()),
                        });
                        reverse = Some(
                            add_reverse_rule(Some(&serial), port, port)
                                .map(|_| format!("USB tunnel ready on tcp:{}", port))
                                .map_err(|err| err.to_string()),
                        );
                    }
                    Ok::<_, anyhow::Error>(EasySetupOutcome {
                        report,
                        adb_available,
                        installed,
                        reverse,
                    })
                })
                .await;

            let _ = this.update_in(cx, |this, window, cx| {
                this.apk_busy = false;
                this.refresh_details();
                match res {
                    Ok(outcome) => {
                        let out_name = outcome
                            .report
                            .output_apk
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("patched.apk")
                            .to_string();
                        let mut lines = vec![format!(
                            "Patched APK ready: {} ({:.1} MiB).",
                            out_name,
                            outcome.report.output_size_bytes as f64 / (1024.0 * 1024.0)
                        )];
                        match &outcome.installed {
                            Some(Ok(_)) => lines.push("Installed on your phone automatically.".to_string()),
                            Some(Err(err)) => lines.push(format!(
                                "Could not install automatically over USB ({}). Copy the APK from backup/ to your phone and install it.",
                                err
                            )),
                            None => {
                                if !outcome.adb_available {
                                    lines.push("No USB phone detected. Copy the APK from backup/ to your phone and install it, or connect via Wi-Fi.".to_string());
                                } else {
                                    lines.push("No USB phone detected. Copy the APK from backup/ to your phone and install it.".to_string());
                                }
                            }
                        }
                        if let Some(Ok(reverse_msg)) = &outcome.reverse {
                            lines.push(reverse_msg.clone());
                        }
                        lines.push("Open SIFAS on your phone and enjoy.".to_string());
                        let msg = lines.join(" ");
                        this.apk_status = Some((false, msg.clone()));
                        this.logs.info(LogSource::Gui, format!("Quick Connect: {}", msg));
                        window.push_notification(
                            Notification::success(
                                "Your game APK is patched and ready for this server.",
                            )
                            .title("Game APK ready"),
                            cx,
                        );
                    }
                    Err(err) => {
                        let msg = format!("Game APK setup failed: {}", err);
                        this.apk_status = Some((true, msg.clone()));
                        this.logs.error(LogSource::Gui, msg.clone());
                        window.push_notification(
                            Notification::error(err.to_string()).title("Game APK setup failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn bridge_usb_and_pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(serial) = self.active_adb_serial() {
            let server_port = self.server_port();
            let control_port = self.control_port();
            let mut ok_ports = Vec::new();
            let mut failures = Vec::new();
            for port in [server_port, control_port] {
                match add_reverse_rule(Some(&serial), port, port) {
                    Ok(()) => ok_ports.push(port),
                    Err(err) => failures.push(format!("tcp:{} ({})", port, err)),
                }
            }
            if !ok_ports.is_empty() {
                let msg = format!(
                    "USB cable bridge ready for phone loopback: {}.",
                    ok_ports
                        .iter()
                        .map(|p| format!("tcp:{}", p))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                self.logs.info(LogSource::Adb, msg);
            }
            if !failures.is_empty() {
                self.logs.warn(
                    LogSource::Adb,
                    format!("USB bridge skipped some ports: {}", failures.join(", ")),
                );
            }
        }
        self.find_and_pair(window, cx);
    }

    fn render_hero(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_2xl()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Connect Phone"),
                    )
                    .child(
                        Pill::primary()
                            .small()
                            .child("One click setup"),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Pair the IdolFestive phone app with this desktop server, or patch and install the SIFAS game APK for this server. Advanced controls live under Advanced at the bottom and in Settings."),
            )
    }

    fn render_pair_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let paired_count = self.authorized_clients.active_count();
        let status_pill = if self.paired_summary.is_some() || paired_count > 0 {
            Pill::success().small().child("Ready")
        } else {
            Pill::secondary().small().child("Not paired")
        };
        let adb_label = match self.adb.as_ref() {
            Some(snap) if snap.adb_available => {
                if let Some(serial) = self.active_adb_serial() {
                    format!("USB phone detected: {}", serial)
                } else {
                    "No USB phone detected".to_string()
                }
            }
            Some(_) => "USB tools not installed (Wi-Fi pairing still works)".to_string(),
            None => "Checking for USB phone...".to_string(),
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box)
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("1. IdolFestive Phone App (control your server from your phone)"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "Works over Wi-Fi. Desktop server: {}. Control port: {}.{}",
                                        if self.server_listening { "running" } else { "will start automatically" },
                                        self.control_port(),
                                        if paired_count > 0 {
                                            format!(" Paired phones: {}.", paired_count)
                                        } else {
                                            String::new()
                                        }
                                    )),
                            ),
                    )
                    .child(status_pill),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.foreground)
                    .child("Put the IdolFestive app on your phone in Client mode, connect both devices to the same Wi-Fi, then press the big button below. Confirm the 6 digit code on your phone."),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if self.control_rpc_wlan_ready() {
                        format!(
                            "Phone access is ready on Wi-Fi (control port {}).",
                            self.control_port()
                        )
                    } else {
                        format!(
                            "Phone access is off right now. Pressing the button turns it on automatically (control port {}).",
                            self.control_port()
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("connect-find-pair-btn")
                            .primary()
                            .icon(IconName::Wifi)
                            .label(if self.find_busy || self.pair_busy {
                                "Connecting..."
                            } else {
                                "Find & Pair My Phone"
                            })
                            .disabled(self.find_busy || self.pair_busy || self.apk_busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.find_and_pair(window, cx);
                            })),
                    )
                    .when(self.server_apk_path.is_some(), |row| {
                        row.child(
                            Button::new("connect-install-app-btn")
                                .outline()
                                .icon(IconName::Smartphone)
                                .label("Install IdolFestive App via USB")
                                .disabled(self.apk_busy || self.active_adb_serial().is_none())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.install_idolfestive_app(window, cx);
                                })),
                        )
                    })
                    .when(self.active_adb_serial().is_some(), |row| {
                        row.child(
                            Button::new("connect-bridge-usb-btn")
                                .outline()
                                .icon(IconName::Usb)
                                .label("Also Bridge USB Cable")
                                .disabled(self.find_busy || self.pair_busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.bridge_usb_and_pair(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(adb_label),
            )
            .when(self.find_busy, |el| {
                el.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(Spinner::new().small())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Scanning your Wi-Fi for the IdolFestive app..."),
                        ),
                )
            })
            .when_some(self.pair_active_sas.clone(), |el, sas| {
                el.child(
                    v_flex()
                        .gap_1()
                        .p_4()
                        .rounded(theme.radius_lg)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.muted_foreground)
                                .child("VERIFICATION CODE (SAS)"),
                        )
                        .child(
                            div()
                                .text_3xl()
                                .font_semibold()
                                .font_family(theme.mono_font_family.clone())
                                .text_color(theme.foreground)
                                .child(sas),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Check that your phone shows this exact code, then tap Trust & Accept on the phone."),
                        ),
                )
            })
            .when_some(self.pair_status.clone(), |el, (is_err, msg)| {
                if is_err {
                    el.child(Alert::warning("connect-pair-status", msg).title("Pairing"))
                } else {
                    el.child(Alert::success("connect-pair-status", msg).title("Pairing"))
                }
            })
            .when(!self.discovered_apks.is_empty(), |el| {
                el.child(
                    v_flex()
                        .gap_2()
                        .children(self.discovered_apks.iter().enumerate().map(|(ix, apk)| {
                            let apk_for_pair = apk.clone();
                            h_flex()
                                .flex_wrap()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .p_3()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.background)
                                .child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(theme.foreground)
                                                .child(apk.device_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(format!("Wi-Fi address {}:{}", apk.ip, apk.pair_tcp_port)),
                                        ),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "connect-pair-device-{}",
                                        ix
                                    )))
                                    .primary()
                                    .small()
                                    .icon(IconName::Check)
                                    .label("Pair This Phone")
                                    .disabled(self.pair_busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.pair_with_discovered(apk_for_pair.clone(), window, cx);
                                    })),
                                )
                        })),
                )
            })
            .when_some(self.paired_summary.clone(), |el, name| {
                el.child(
                    Alert::success(
                        "connect-paired-done",
                        format!(
                            "Connected to {}. You can now open the Manage tab on your phone, or leave it in Client mode.",
                            name
                        ),
                    )
                    .title("Phone connected"),
                )
            })
    }

    fn render_game_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let src_label = self
            .source_apk
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "No stock SIFAS APK found yet. Choose it below.".to_string());
        let ready_checks = self.key_pair_ready && self.bridge_ready;
        v_flex()
            .gap_3()
            .p_4()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box)
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("2. SIFAS Game APK (play the game against this desktop server)"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("One click generates keys if needed, patches the APK for USB and Wi-Fi, installs it over USB when a phone is connected, and sets up the USB tunnel."),
                            ),
                    )
                    .child(if ready_checks {
                        Pill::success().small().child("Bridge ready")
                    } else {
                        Pill::warning().small().child("Bridge files missing")
                    }),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("connect-choose-game-apk")
                            .outline()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label("Choose Stock SIFAS APK")
                            .disabled(self.apk_busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_source_apk(window, cx);
                            })),
                    )
                    .child(
                        Pill::secondary()
                            .small()
                            .child(if self.key_pair_ready {
                                "Server keys: ready"
                            } else {
                                "Server keys: will be generated"
                            }),
                    )
                    .child(
                        Pill::secondary()
                            .small()
                            .child(if self.bridge_ready {
                                "Bridge: ready"
                            } else {
                                "Bridge: missing"
                            }),
                    )
                    .child(
                        Pill::secondary()
                            .small()
                            .child(if self.adb.as_ref().is_some_and(|s| s.devices.iter().any(|d| d.is_online())) {
                                "USB phone: connected"
                            } else {
                                "USB phone: not connected"
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(src_label),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "Output: {}",
                        self.output_apk.display()
                    )),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("connect-easy-game-setup-btn")
                            .primary()
                            .icon(IconName::Zap)
                            .label(if self.apk_busy {
                                "Setting up..."
                            } else {
                                "Patch & Install Game APK (One Click)"
                            })
                            .disabled(
                                self.apk_busy
                                    || self.find_busy
                                    || self.pair_busy
                                    || self.source_apk.is_none()
                                    || !self.bridge_ready,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_easy_game_setup(window, cx);
                            })),
                    )
                    .child(
                        Button::new("connect-more-patch-options")
                            .outline()
                            .small()
                            .icon(IconName::SlidersHorizontal)
                            .label("More patch options")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ConnectEvent::OpenApkPatcher);
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("The stock APK must be obtained by you from APKPure. No download links are provided. If no USB phone is connected, the patched APK is saved in backup/ for manual copy."),
            )
            .when(self.apk_busy, |el| {
                el.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(Spinner::new().small())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Working on keys, APK patch, install, and USB tunnel..."),
                        ),
                )
            })
            .when_some(self.apk_status.clone(), |el, (is_err, msg)| {
                if is_err {
                    el.child(Alert::warning("connect-apk-status", msg).title("Game APK"))
                } else {
                    el.child(Alert::success("connect-apk-status", msg).title("Game APK"))
                }
            })
    }

    fn render_advanced_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .gap_2()
            .p_4()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Advanced (you can ignore this)"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Manual pairing keys, access scope, bind addresses, and every APK tweak live here and in the dedicated tabs."),
                            ),
                    )
                    .child(
                        Button::new("connect-toggle-advanced")
                            .ghost()
                            .small()
                            .icon(if self.show_advanced {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .label(if self.show_advanced { "Hide" } else { "Show" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_advanced = !this.show_advanced;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.show_advanced, |el| {
                el.child(
                    v_flex()
                        .gap_2p5()
                        .pt_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "Control RPC bind: {} | Wi-Fi address: {} | Paired phones: {}",
                                    self.config
                                        .as_ref()
                                        .map(|c| c.control_rpc_address.clone())
                                        .unwrap_or_else(|| "unknown".to_string()),
                                    self.lan_ip
                                        .clone()
                                        .unwrap_or_else(|| "not detected".to_string()),
                                    self.authorized_clients.active_count()
                                )),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(theme.muted_foreground)
                                        .child("Grant scope:"),
                                )
                                .child(
                                    RadioGroup::horizontal("connect-pair-scope-radio")
                                        .children(["Admin (full control)", "Read-only"])
                                        .selected_index(Some(if self.scope_read_only { 1 } else { 0 }))
                                        .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                            this.scope_read_only = *ix == 1;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    Button::new("connect-open-settings")
                                        .outline()
                                        .small()
                                        .icon(IconName::Settings)
                                        .label("Remote & Web Admin Settings")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            cx.emit(ConnectEvent::OpenSettings);
                                        })),
                                )
                                .child(
                                    Button::new("connect-open-apk-patcher")
                                        .outline()
                                        .small()
                                        .icon(IconName::Zap)
                                        .label("Full APK Patcher")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            cx.emit(ConnectEvent::OpenApkPatcher);
                                        })),
                                )
                                .child(
                                    Button::new("connect-open-adb")
                                        .outline()
                                        .small()
                                        .icon(IconName::Usb)
                                        .label("ADB & Devices")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            cx.emit(ConnectEvent::OpenAdb);
                                        })),
                                ),
                        ),
                )
            })
    }
}

fn find_built_server_apk(workspace_root: &Path) -> Option<PathBuf> {
    let dist = workspace_root.join("dist/android");
    for name in [
        "idolfestive-server-release.apk",
        "idolfestive-server-debug.apk",
    ] {
        let candidate = dist.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn pick_default_source_apk(workspace_root: &Path) -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = discover_workspace_apks(workspace_root)
        .into_iter()
        .filter(|p| {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            !name.contains("idolfestive-server")
                && !name.ends_with("_patched.apk")
                && !name.contains("-patched")
        })
        .collect();
    candidates
        .iter()
        .find(|p| {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            name.contains("unpatched") || name.contains("apkpure") || name.contains("llas")
        })
        .cloned()
        .or_else(|| candidates.first().cloned())
}

fn suggest_easy_output_apk(workspace_root: &Path, source_apk: &Path) -> PathBuf {
    let stem = source_apk
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("LLAS");
    let clean = stem
        .trim_end_matches("_Unpatched")
        .trim_end_matches("-Unpatched")
        .trim_end_matches("_patched")
        .trim_end_matches("-patched");
    let dir = if workspace_root.join("backup").exists() {
        workspace_root.join("backup")
    } else {
        workspace_root.to_path_buf()
    };
    let target = dir.join(format!("{}_ready.apk", clean));
    if target.exists() {
        dir.join(format!("{}_ready2.apk", clean))
    } else {
        target
    }
}

impl Render for ConnectPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        if !self.loaded && self.load_error.is_none() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .p_6()
                .child(Spinner::new().large())
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Loading server settings..."),
                )
                .into_any_element();
        }
        let mut content = v_flex()
            .id("connect-panel-scroll")
            .size_full()
            .overflow_y_scrollbar()
            .p_6()
            .gap_4()
            .child(self.render_hero(cx));
        if let Some(err) = self.load_error.clone() {
            content = content.child(
                v_flex()
                    .gap_2()
                    .child(
                        Alert::warning(
                            "connect-load-err",
                            format!(
                                "Required server directories were not found. Server files can live anywhere on disk: open Settings -> Data Paths to point IdolFestive to your folders.\n\nDetails: {}",
                                err
                            ),
                        )
                        .title("Server directories not configured"),
                    )
                    .child(
                        h_flex().gap_2().child(
                            Button::new("connect-open-settings-paths")
                                .primary()
                                .icon(IconName::Settings)
                                .label("Configure Paths in Settings")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(ConnectEvent::OpenSettings);
                                })),
                        ),
                    ),
            );
        }
        content
            .child(self.render_pair_card(cx))
            .child(self.render_game_card(cx))
            .child(self.render_advanced_card(cx))
            .into_any_element()
    }
}
