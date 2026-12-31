use crate::pill::Pill;
use crate::app_state::{LoadStatus, RuntimeSnapshot};
use idolfestive_clientdb::{
    ApkBaseKind, ApkInspectionReport, ApkPatchReport, ApkPatchRequest, HostSigningTools,
    build_bridge_config_json, detect_billing_overlay_dex, detect_rust_bridge_artifacts,
    detect_rust_main_shim, discover_workspace_apks, inspect_apk_with_workspace, patch_apk,
};
use idolfestive_core::RsaKeys;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    description_list::{DescriptionItem, DescriptionList},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    form::Field,
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    scroll::ScrollableElement as _,
    switch::Switch,
    tab::{Tab, TabBar},

    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApkTab {
    Patch,
    Audit,
}

impl ApkTab {
    fn from_ix(ix: usize) -> Self {
        match ix {
            1 => Self::Audit,
            _ => Self::Patch,
        }
    }

    fn to_ix(self) -> usize {
        match self {
            Self::Patch => 0,
            Self::Audit => 1,
        }
    }
}

pub struct ApkPatcherPanel {
    workspace_root: PathBuf,
    public_key_pem: Option<PathBuf>,
    server_rsa_sha1: Option<String>,
    source_apk_path: Option<PathBuf>,
    output_apk_path: PathBuf,
    output_customized: bool,
    server_url_input: Entity<InputState>,
    active_tab: ApkTab,
    show_advanced: bool,
    confirm_rotate_rsa: bool,
    replace_rsa_key: bool,
    strip_embedded_zip: bool,
    strip_stock_incompatible_libs: bool,
    apply_stock_delta: bool,
    inject_rust_bridge: bool,
    inject_billing_overlay: bool,
    redirect_telemetry_to_server: bool,
    bridge_lib_so: Option<PathBuf>,
    unpack_lib_so: Option<PathBuf>,
    main_shim_so: Option<PathBuf>,
    billing_overlay_dex: Option<PathBuf>,
    discovered_apks: Vec<PathBuf>,
    inspected_path: Option<PathBuf>,
    inspection: Option<ApkInspectionReport>,
    last_patch_report: Option<ApkPatchReport>,
    last_error: Option<String>,
    tools: HostSigningTools,
    busy: bool,
    busy_label: &'static str,
    worker_task: Option<Task<()>>,
    picker_task: Option<Task<()>>,
}

impl ApkPatcherPanel {
    pub fn new(workspace_root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let default_apk = detect_default_apk(&workspace_root);
        let output_apk_path = default_apk
            .as_deref()
            .map(|src| suggest_output_apk_path(&workspace_root, src))
            .unwrap_or_else(|| workspace_root.join("backup/LLAS_patched.apk"));
        let (bridge_lib_so, unpack_lib_so) = detect_rust_bridge_artifacts(&workspace_root);
        let main_shim_so = detect_rust_main_shim(&workspace_root);
        let billing_overlay_dex = detect_billing_overlay_dex(&workspace_root);
        let discovered_apks = discover_workspace_apks(&workspace_root);
        let bridge_ready =
            bridge_lib_so.is_some() && (unpack_lib_so.is_some() || main_shim_so.is_some());
        let billing_ready = bridge_ready && billing_overlay_dex.is_some();

        let server_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("http://192.168.1.50:8080, http://127.0.0.1:8080")
                .default_value("http://127.0.0.1:8080")
        });

        Self {
            workspace_root,
            public_key_pem: None,
            server_rsa_sha1: None,
            source_apk_path: default_apk,
            output_apk_path,
            output_customized: false,
            server_url_input,
            active_tab: ApkTab::Patch,
            show_advanced: false,
            confirm_rotate_rsa: false,
            replace_rsa_key: true,
            strip_embedded_zip: true,
            strip_stock_incompatible_libs: true,
            apply_stock_delta: true,
            inject_rust_bridge: bridge_ready,
            inject_billing_overlay: billing_ready,
            redirect_telemetry_to_server: true,
            bridge_lib_so,
            unpack_lib_so,
            main_shim_so,
            billing_overlay_dex,
            discovered_apks,
            inspected_path: None,
            inspection: None,
            last_patch_report: None,
            last_error: None,
            tools: HostSigningTools::detect(),
            busy: false,
            busy_label: "",
            worker_task: None,
            picker_task: None,
        }
    }

    fn is_current_apk_inspected(&self) -> bool {
        self.source_apk_path.is_some()
            && self.inspection.is_some()
            && self.inspected_path == self.source_apk_path
    }

    fn missing_required_tools(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.tools.zipalign.is_none() {
            missing.push("zipalign");
        }
        if self.tools.apksigner.is_none() {
            missing.push("apksigner");
        }
        if self.tools.keytool.is_none() {
            missing.push("keytool");
        }
        missing
    }

    fn select_and_inspect_apk(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.output_customized {
            self.output_apk_path = suggest_output_apk_path(&self.workspace_root, &path);
        }
        self.source_apk_path = Some(path);
        self.last_patch_report = None;
        self.confirm_rotate_rsa = false;
        self.inspect_current(window, cx);
    }

    fn browse_source_apk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial_dir = self
            .source_apk_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.workspace_root.clone());

        let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select SIFAS APK".into()),
        });

        self.picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt_rx.await {
                Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(_)) | Err(_) => {
                    cx.background_spawn(async move { fallback_pick_open_apk(&initial_dir) })
                        .await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(path)) => {
                        if !has_apk_extension(&path) {
                            window.push_notification(
                                Notification::warning(
                                    "Please select an Android .apk file.",
                                )
                                .title("Unsupported file type"),
                                cx,
                            );
                            return;
                        }
                        this.select_and_inspect_apk(path, window, cx);
                    }
                    Ok(None) => {}
                    Err(err) => {
                        window.push_notification(
                            Notification::error(format!("Could not open file picker: {}", err))
                                .title("File picker unavailable"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn browse_output_apk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let out_dir = self
            .output_apk_path
            .parent()
            .filter(|p| p.exists())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| {
                let b = self.workspace_root.join("backup");
                if b.exists() {
                    b
                } else {
                    self.workspace_root.clone()
                }
            });
        let suggested_name = self
            .output_apk_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("LLAS_patched.apk")
            .to_string();

        let prompt_rx = cx.prompt_for_new_path(&out_dir, Some(&suggested_name));
        let fallback_dir = out_dir.clone();
        let fallback_name = suggested_name.clone();

        self.picker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt_rx.await {
                Ok(Ok(Some(path))) => Ok(Some(path)),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(_)) | Err(_) => {
                    cx.background_spawn(async move {
                        fallback_pick_save_apk(&fallback_dir, &fallback_name)
                    })
                    .await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Some(raw)) => {
                        let chosen = ensure_apk_extension(raw);
                        if this.source_apk_path.as_ref() == Some(&chosen) {
                            window.push_notification(
                                Notification::warning(
                                    "Choose a different filename so the source APK is not overwritten.",
                                )
                                .title("Same as source APK"),
                                cx,
                            );
                            return;
                        }
                        this.output_apk_path = chosen;
                        this.output_customized = true;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        window.push_notification(
                            Notification::error(format!("Could not open save dialog: {}", err))
                                .title("Save dialog unavailable"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn set_status(&mut self, status: &LoadStatus, window: &mut Window, cx: &mut Context<Self>) {
        if let LoadStatus::Loaded(snap) = status {
            let snap: &RuntimeSnapshot = snap.as_ref();
            self.workspace_root = snap.paths.workspace_root.clone();
            let pub_pem = snap.paths.public_key_pem.canonical_path.clone();
            self.server_rsa_sha1 = RsaKeys::public_key_xml_sha1_from_pem(&pub_pem).ok();
            self.public_key_pem = Some(pub_pem);
            let (bridge_so, unpack_so) = detect_rust_bridge_artifacts(&self.workspace_root);
            self.bridge_lib_so = bridge_so;
            self.unpack_lib_so = unpack_so;
            self.main_shim_so = detect_rust_main_shim(&self.workspace_root);
            self.billing_overlay_dex = detect_billing_overlay_dex(&self.workspace_root);
            self.discovered_apks = discover_workspace_apks(&self.workspace_root);
            let default_url = format!(
                "http://{}",
                snap.config
                    .server_address
                    .replace("0.0.0.0:", "127.0.0.1:")
            );
            if self.server_url_input.read(cx).value().trim() == "http://127.0.0.1:8080"
                && default_url != "http://127.0.0.1:8080"
            {
                self.server_url_input
                    .update(cx, |s, cx| s.set_value(default_url, window, cx));
            }
            if self.source_apk_path.is_none()
                && let Some(first) = detect_default_apk(&self.workspace_root)
                    .or_else(|| self.discovered_apks.first().cloned())
            {
                if !self.output_customized {
                    self.output_apk_path = suggest_output_apk_path(&self.workspace_root, &first);
                }
                self.source_apk_path = Some(first);
            }
            if self.inspection.is_none() && self.source_apk_path.is_some() {
                self.inspect_current(window, cx);
            }
        }
    }

    fn generate_user_rsa_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ws = self.workspace_root.clone();
        self.busy = true;
        self.busy_label = "Generating keypair...";
        self.confirm_rotate_rsa = false;
        self.last_error = None;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let priv_path = ws.join("privatekey.pem");
                    let pub_path = ws.join("publickey.pem");
                    RsaKeys::generate_and_save(&priv_path, &pub_path, 1024)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.busy_label = "";
                match res {
                    Ok(report) => {
                        this.public_key_pem = Some(report.public_key_path.clone());
                        this.server_rsa_sha1 = Some(report.public_key_xml_sha1.clone());
                        window.push_notification(
                            Notification::success(format!(
                                "Saved RSA-1024 keypair (SHA-1: {}). Re-patch your APK to embed it.",
                                &report.public_key_xml_sha1[..12]
                            ))
                            .title("New RSA keypair generated"),
                            cx,
                        );
                        if this.source_apk_path.is_some() {
                            this.inspect_current(window, cx);
                        }
                    }
                    Err(err) => {
                        this.last_error = Some(err.to_string());
                        window.push_notification(
                            Notification::error(err.to_string()).title("Key generation failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn inspect_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(src_path) = self.source_apk_path.clone() else {
            window.push_notification(
                Notification::warning("Choose a SIFAS APK first.").title("No APK selected"),
                cx,
            );
            return;
        };
        let pem = self.public_key_pem.clone();
        let ws = self.workspace_root.clone();
        self.busy = true;
        self.busy_label = "Inspecting APK...";
        self.last_error = None;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let inspect_target = src_path.clone();
            let res = cx
                .background_spawn(async move {
                    inspect_apk_with_workspace(&inspect_target, pem.as_deref(), Some(&ws))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.busy_label = "";
                let (bridge_so, unpack_so) = detect_rust_bridge_artifacts(&this.workspace_root);
                this.bridge_lib_so = bridge_so;
                this.unpack_lib_so = unpack_so;
                this.main_shim_so = detect_rust_main_shim(&this.workspace_root);
                this.billing_overlay_dex = detect_billing_overlay_dex(&this.workspace_root);
                match res {
                    Ok(report) => {
                        this.tools = report.tools.clone();
                        this.strip_embedded_zip = report.has_embedded_server_zip;
                        this.strip_stock_incompatible_libs = report.structure.has_armeabi_v7a
                            || !report.structure.firebase_cpp_libs.is_empty();
                        this.apply_stock_delta =
                            report.structure.eos_crash_patch_status == "stock_delta_ready";
                        if report.structure.base_kind == ApkBaseKind::StockOfficial {
                            this.replace_rsa_key = true;
                            this.inject_rust_bridge =
                                this.bridge_lib_so.is_some() && this.main_shim_so.is_some();
                        } else if report.structure.has_unity_bridge_dex_hook {
                            this.inject_rust_bridge =
                                this.bridge_lib_so.is_some() && this.unpack_lib_so.is_some();
                        }
                        this.inject_billing_overlay =
                            this.inject_rust_bridge && this.billing_overlay_dex.is_some();
                        this.inspected_path = Some(src_path);
                        this.inspection = Some(report);
                        this.last_error = None;
                    }
                    Err(err) => {
                        this.inspected_path = None;
                        this.inspection = None;
                        this.last_error = Some(err.to_string());
                        window.push_notification(
                            Notification::error(err.to_string()).title("APK inspection failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn run_patch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_current_apk_inspected() {
            window.push_notification(
                Notification::warning(
                    "Choose and inspect a source APK before patching.",
                )
                .title("Inspection required"),
                cx,
            );
            return;
        }
        let Some(source_apk) = self.source_apk_path.clone() else {
            return;
        };
        let output_apk = self.output_apk_path.clone();
        let new_server_url = self.server_url_input.read(cx).value().trim().to_string();

        if new_server_url.is_empty() {
            window.push_notification(
                Notification::warning("Enter at least one server URL (e.g. http://192.168.1.50:8080).")
                    .title("Missing server URL"),
                cx,
            );
            return;
        }
        if !source_apk.exists() {
            window.push_notification(
                Notification::warning(format!("Source APK not found: {}", source_apk.display()))
                    .title("File missing"),
                cx,
            );
            return;
        }
        if output_apk == source_apk {
            window.push_notification(
                Notification::warning("Output APK must be saved to a different path than the source APK.")
                    .title("Output conflict"),
                cx,
            );
            return;
        }

        let (detected_bridge, detected_unpack) = detect_rust_bridge_artifacts(&self.workspace_root);
        self.bridge_lib_so = detected_bridge;
        self.unpack_lib_so = detected_unpack;
        self.main_shim_so = detect_rust_main_shim(&self.workspace_root);
        self.billing_overlay_dex = detect_billing_overlay_dex(&self.workspace_root);

        let req = ApkPatchRequest {
            source_apk,
            output_apk,
            workspace_root: self.workspace_root.clone(),
            new_server_url: new_server_url.clone(),
            server_public_key_pem: self.public_key_pem.clone(),
            replace_rsa_key: self.replace_rsa_key,
            strip_embedded_server_zip: self.strip_embedded_zip || self.inject_rust_bridge,
            strip_stock_incompatible_libs: self.strip_stock_incompatible_libs,
            apply_stock_delta: self.apply_stock_delta,
            redirect_telemetry_to_server: self.redirect_telemetry_to_server,
            inject_rust_bridge: self.inject_rust_bridge,
            bridge_lib_so: self.bridge_lib_so.clone(),
            unpack_lib_so: self.unpack_lib_so.clone(),
            main_shim_so: self.main_shim_so.clone(),
            bridge_config_json: if self.inject_rust_bridge {
                Some(build_bridge_config_json(&new_server_url))
            } else {
                None
            },
            inject_billing_overlay: self.inject_rust_bridge && self.inject_billing_overlay,
            billing_overlay_dex: self.billing_overlay_dex.clone(),
        };

        self.busy = true;
        self.busy_label = "Patching & signing...";
        self.last_error = None;
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx.background_spawn(async move { patch_apk(&req) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.busy_label = "";
                match res {
                    Ok(report) => {
                        let out_name = report
                            .output_apk
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("patched.apk")
                            .to_string();
                        window.push_notification(
                            Notification::success(format!(
                                "Saved {} ({:.1} MiB) in {:.1}s.",
                                out_name,
                                report.output_size_bytes as f64 / (1024.0 * 1024.0),
                                report.elapsed_ms / 1000.0,
                            ))
                            .title("Patched APK ready"),
                            cx,
                        );
                        this.last_patch_report = Some(report);
                    }
                    Err(err) => {
                        this.last_error = Some(err.to_string());
                        window.push_notification(
                            Notification::error(err.to_string()).title("APK patching failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn install_via_adb(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(adb) = self.tools.adb.clone() else {
            return;
        };
        let apk_path = self
            .last_patch_report
            .as_ref()
            .map(|r| r.output_apk.clone())
            .unwrap_or_else(|| self.output_apk_path.clone());
        if !apk_path.exists() {
            window.push_notification(
                Notification::warning("Patch an APK first before installing via ADB."),
                cx,
            );
            return;
        }
        self.busy = true;
        self.busy_label = "Installing via ADB...";
        cx.notify();

        self.worker_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let out = Command::new(&adb)
                        .args(["install", "-r"])
                        .arg(&apk_path)
                        .output()?;
                    if out.status.success() {
                        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
                    } else {
                        anyhow::bail!(
                            "{} {}",
                            String::from_utf8_lossy(&out.stdout).trim(),
                            String::from_utf8_lossy(&out.stderr).trim()
                        )
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.busy_label = "";
                match res {
                    Ok(msg) => {
                        window.push_notification(
                            Notification::success(if msg.is_empty() {
                                "Installed patched APK on connected Android device.".to_string()
                            } else {
                                msg
                            })
                            .title("ADB install succeeded"),
                            cx,
                        );
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(err.to_string()).title("ADB install failed"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn active_options_summary(&self) -> String {
        let mut parts: Vec<&'static str> = Vec::new();
        if self.apply_stock_delta {
            parts.push("EOS/crash delta");
        }
        if self.strip_stock_incompatible_libs {
            parts.push("16 KB arm64 cleanup");
        }
        if self.strip_embedded_zip || self.inject_rust_bridge {
            parts.push("strip legacy zip");
        }
        if self.replace_rsa_key {
            parts.push("server RSA key");
        }
        if self.redirect_telemetry_to_server {
            parts.push("local telemetry");
        }
        if self.inject_rust_bridge && self.inject_billing_overlay {
            parts.push("Private Exchange UI");
        }
        if parts.is_empty() {
            "URL patch only".to_string()
        } else {
            parts.join(", ")
        }
    }

    fn render_patch_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let inspected = self.is_current_apk_inspected();
        let missing_tools = self.missing_required_tools();

        let (src_name, src_dir_label) = match self.source_apk_path.as_ref() {
            Some(p) => (
                file_name_or_full(p),
                compact_parent_dir(p, &self.workspace_root),
            ),
            None => (
                "No source APK selected".to_string(),
                "Choose a stock 3.12.0 or pre-patched SIFAS .apk file".to_string(),
            ),
        };

        let out_name = file_name_or_full(&self.output_apk_path);
        let out_dir_label = compact_parent_dir(&self.output_apk_path, &self.workspace_root);

        let inspection_status_tag = if self.busy && self.busy_label.contains("Inspecting") {
            Pill::secondary().small().child("Inspecting...")
        } else if let Some(ref info) = self.inspection
            && inspected
        {
            match info.structure.base_kind {
                ApkBaseKind::StockOfficial => {
                    Pill::secondary().small().child("Stock 3.12.0")
                }
                ApkBaseKind::PrePatchedEmbedded => {
                    Pill::secondary().small().child("Pre-Patched (Embedded)")
                }
                ApkBaseKind::PrePatchedExternal => {
                    Pill::success().small().child("Pre-Patched")
                }
                ApkBaseKind::UnknownCustom => {
                    Pill::warning().small().child("Custom APK")
                }
            }
        } else if self.source_apk_path.is_some() {
            Pill::warning().small().child("Not inspected")
        } else {
            Pill::secondary().small().child("Select APK")
        };

        let is_stock_apk = self
            .inspection
            .as_ref()
            .is_some_and(|i| i.structure.base_kind == ApkBaseKind::StockOfficial);
        let has_embedded_zip = self
            .inspection
            .as_ref()
            .is_some_and(|i| i.has_embedded_server_zip);

        let can_adb_install = self.tools.adb.is_some()
            && (self.last_patch_report.is_some() || self.output_apk_path.exists());

        v_flex()
            .id("apk-patch-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .gap_4()
            .when(!missing_tools.is_empty(), |col| {
                col.child(
                    Alert::warning(
                        "apk-missing-tools-alert",
                        format!(
                            "Missing host tool(s): {}. Install Android SDK build-tools and JDK to align and sign APKs.",
                            missing_tools.join(", ")
                        ),
                    )
                    .title("Host toolchain incomplete"),
                )
            })
            .when_some(self.last_error.clone(), |col, err| {
                col.child(Alert::error("apk-err-alert", err).title("APK operation failed"))
            })
            // Result banner right at top when a patched APK was just built
            .when_some(self.last_patch_report.clone(), |col, rep| {
                let out_file = file_name_or_full(&rep.output_apk);
                let out_parent = compact_parent_dir(&rep.output_apk, &self.workspace_root);
                let sign_text = if rep.verified {
                    "Signed & verified"
                } else if rep.signed {
                    "Signed"
                } else {
                    "Unsigned"
                };
                let align_text = if rep.output_16kb_ready {
                    "16 KB ready"
                } else {
                    "4 KB lib present"
                };
                col.child(
                    h_flex()
                        .id("apk-done-banner")
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .p_4()
                        .rounded(theme.radius_lg)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.group_box)
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w(px(240.))
                                .items_start()
                                .gap_2p5()
                                .child(
                                    div().pt_0p5().child(
                                        Icon::new(IconName::CircleCheck)
                                            .small()
                                            .text_color(theme.success),
                                    ),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_0p5()
                                        .child(
                                            h_flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .text_color(theme.foreground)
                                                        .child(format!("Patched APK ready: {}", out_file)),
                                                )
                                                .child(Pill::success().small().child(sign_text)),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(format!(
                                                    "{}  ·  {:.1} MiB in {:.1}s  ·  {}  ·  {}",
                                                    out_parent,
                                                    rep.output_size_bytes as f64 / (1024.0 * 1024.0),
                                                    rep.elapsed_ms / 1000.0,
                                                    align_text,
                                                    rep.new_server_url,
                                                )),
                                        ),
                                ),
                        )
                        .when(self.tools.adb.is_some(), |row| {
                            row.child(
                                Button::new("apk-done-adb-btn")
                                    .outline()
                                    .small()
                                    .icon(IconName::Smartphone)
                                    .label("Install via ADB")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.install_via_adb(window, cx);
                                    })),
                            )
                        }),
                )
            })
            // Step 1: Source APK Picker Card (File Picker + Quick-Pick Workspace APKs)
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_4()
                    .gap_3()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_medium()
                                                    .text_color(theme.muted_foreground)
                                                    .child("Source APK"),
                                            )
                                            .child(inspection_status_tag),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(src_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(if let Some(ref info) = self.inspection
                                                && inspected
                                            {
                                                format!(
                                                    "{}  ·  {}  ·  {:.1} MiB",
                                                    src_dir_label,
                                                    info.detected_region,
                                                    info.apk_size_bytes as f64 / (1024.0 * 1024.0),
                                                )
                                            } else {
                                                src_dir_label
                                            }),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("apk-browse-src-btn")
                                            .outline()
                                            .small()
                                            .icon(IconName::Folder)
                                            .label("Choose APK...")
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.browse_source_apk(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .when(!self.discovered_apks.is_empty(), |card| {
                        card.child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .pt_2()
                                .border_t_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Workspace APKs:"),
                                )
                                .children(self.discovered_apks.iter().enumerate().map(|(ix, p)| {
                                    let p_clone = p.clone();
                                    let fname = file_name_or_full(p);
                                    let is_sel = self.source_apk_path.as_ref() == Some(p);
                                    let mut btn = Button::new(("apk-quick-pick", ix))
                                        .xsmall()
                                        .disabled(self.busy)
                                        .label(fname)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_and_inspect_apk(
                                                p_clone.clone(),
                                                window,
                                                cx,
                                            );
                                        }));
                                    btn = if is_sel {
                                        btn.secondary()
                                    } else {
                                        btn.ghost()
                                    };
                                    btn
                                })),
                        )
                    })
                    .when_some(self.inspection.clone().filter(|_| inspected), |card, info| {
                        let req_count = info
                            .structure
                            .action_plan
                            .iter()
                            .filter(|a| a.severity == "required" || a.severity == "warning")
                            .count();
                        let summary_line = summarize_inspection_plan(&info);
                        card.child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .pt_2()
                                .border_t_1()
                                .border_color(theme.border)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(220.))
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(summary_line),
                                )
                                .child(
                                    Button::new("apk-open-audit-btn")
                                        .ghost()
                                        .xsmall()
                                        .label(if req_count > 0 {
                                            format!("View audit ({} checks)", info.structure.action_plan.len())
                                        } else {
                                            "View audit".to_string()
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.active_tab = ApkTab::Audit;
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
            // Step 2: Essential Patch Settings + Collapsible Advanced Options
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_4()
                    .gap_4()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        Field::new()
                            .label("Server URL(s)")
                            .description(if self.inject_rust_bridge {
                                "Comma-separated server addresses. The fastest healthy link wins on launch."
                            } else {
                                "Use http://127.0.0.1:8080 for USB ADB play, or http://<PC-LAN-IP>:8080 for Wi-Fi."
                            })
                            .child(Input::new(&self.server_url_input).small()),
                    )
                    // Output APK File Location Picker
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .p_3()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.group_box)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(200.))
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(theme.muted_foreground)
                                            .child("Save patched APK to"),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(out_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(out_dir_label),
                                    ),
                            )
                            .child(
                                Button::new("apk-browse-out-btn")
                                    .outline()
                                    .small()
                                    .icon(IconName::Folder)
                                    .label("Change location...")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browse_output_apk(window, cx);
                                    })),
                            ),
                    )
                    // Primary Connection Mode Switch
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .text_color(theme.foreground)
                                            .child("Rust bridge interceptor"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child("Live server failover, Toast alerts, and LAN host auto-discovery."),
                                    ),
                            )
                            .child(
                                Switch::new("apk-inject-bridge")
                                    .checked(self.inject_rust_bridge)
                                    .label(if self.inject_rust_bridge {
                                        "Enabled"
                                    } else {
                                        "Direct URL"
                                    })
                                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                        this.inject_rust_bridge = *checked;
                                        if *checked {
                                            this.strip_embedded_zip = true;
                                            this.inject_billing_overlay =
                                                this.billing_overlay_dex.is_some();
                                        } else {
                                            this.inject_billing_overlay = false;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    // Progressive Disclosure: Advanced Patch Options
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap_3()
                            .pt_3()
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w(px(200.))
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child("Advanced patch options"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .truncate()
                                                    .child(format!(
                                                        "Active: {}",
                                                        self.active_options_summary()
                                                    )),
                                            ),
                                    )
                                    .child(
                                        Button::new("apk-toggle-advanced-btn")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Settings)
                                            .label(if self.show_advanced {
                                                "Hide options"
                                            } else {
                                                "Customize"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_advanced = !this.show_advanced;
                                                if !this.show_advanced {
                                                    this.confirm_rotate_rsa = false;
                                                }
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when(self.show_advanced, |adv| {
                                adv.child(
                                    v_flex()
                                        .w_full()
                                        .min_w_0()
                                        .p_3()
                                        .gap_3()
                                        .rounded(theme.radius)
                                        .border_1()
                                        .border_color(theme.border)
                                        .bg(theme.group_box)
                                        .when(is_stock_apk || self.apply_stock_delta, |col| {
                                            col.child(render_option_row(
                                                "Stock 3.12.0 EOS & crash fix",
                                                "Applies verified libil2cpp.so and libunity.so binary delta while preserving stock libPenguin.so.",
                                                Switch::new("apk-stock-delta")
                                                    .checked(self.apply_stock_delta)
                                                    .on_change(cx.listener(
                                                        |this, checked: &bool, _, cx| {
                                                            this.apply_stock_delta = *checked;
                                                            cx.notify();
                                                        },
                                                    )),
                                                cx,
                                            ))
                                        })
                                        .child(render_option_row(
                                            "Android 15 16 KB library cleanup",
                                            "Removes 32-bit armeabi-v7a and 4 KB Firebase C++ libraries for ARM64 16 KB page alignment.",
                                            Switch::new("apk-strip-stock-bloat")
                                                .checked(self.strip_stock_incompatible_libs)
                                                .on_change(cx.listener(
                                                    |this, checked: &bool, _, cx| {
                                                        this.strip_stock_incompatible_libs =
                                                            *checked;
                                                        cx.notify();
                                                    },
                                                )),
                                            cx,
                                        ))
                                        .when(has_embedded_zip || !self.inject_rust_bridge, |col| {
                                            col.child(render_option_row(
                                                "Strip legacy idolfestive.zip",
                                                "Drops the bundled ~348 MiB Go server archive so the patched APK stays compact.",
                                                Switch::new("apk-strip-embedded")
                                                    .checked(
                                                        self.strip_embedded_zip
                                                            || self.inject_rust_bridge,
                                                    )
                                                    .on_change(cx.listener(
                                                        |this, checked: &bool, _, cx| {
                                                            this.strip_embedded_zip = *checked;
                                                            cx.notify();
                                                        },
                                                    )),
                                                cx,
                                            ))
                                        })
                                        .child(render_option_row(
                                            "Redirect telemetry locally",
                                            "Routes Firebase, Crashlytics, SmartBeat, and Adjust URLs to your local server.",
                                            Switch::new("apk-redirect-telemetry")
                                                .checked(self.redirect_telemetry_to_server)
                                                .on_change(cx.listener(
                                                    |this, checked: &bool, _, cx| {
                                                        this.redirect_telemetry_to_server =
                                                            *checked;
                                                        cx.notify();
                                                    },
                                                )),
                                            cx,
                                        ))
                                        .child(render_option_row(
                                            "Private Exchange checkout overlay",
                                            if self.billing_overlay_dex.is_some() {
                                                "Bundles classes2.dex Material 3 in-game currency checkout for All Stars Pass, Special Deals, and Star Gems (requires Rust bridge)."
                                            } else {
                                                "Build android/billing-overlay/classes2.dex first via scripts/idolfestive_build.py billing-dex."
                                            },
                                            Switch::new("apk-inject-billing-overlay")
                                                .checked(
                                                    self.inject_rust_bridge
                                                        && self.inject_billing_overlay,
                                                )
                                                .disabled(
                                                    !self.inject_rust_bridge
                                                        || self.billing_overlay_dex.is_none(),
                                                )
                                                .on_change(cx.listener(
                                                    |this, checked: &bool, _, cx| {
                                                        this.inject_billing_overlay = *checked;
                                                        cx.notify();
                                                    },
                                                )),
                                            cx,
                                        ))
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .min_w_0()
                                                .gap_2()
                                                .pt_2()
                                                .border_t_1()
                                                .border_color(theme.border)
                                                .child(render_option_row(
                                                    "Embed server RSA public key",
                                                    &match self.server_rsa_sha1.as_deref() {
                                                        Some(sha) => format!(
                                                            "Active server key SHA-1: {}...",
                                                            &sha[..12.min(sha.len())]
                                                        ),
                                                        None => "Embeds publickey.pem so the client trusts your server."
                                                            .to_string(),
                                                    },
                                                    Switch::new("apk-replace-rsa")
                                                        .checked(self.replace_rsa_key)
                                                        .on_change(cx.listener(
                                                            |this, checked: &bool, _, cx| {
                                                                this.replace_rsa_key = *checked;
                                                                cx.notify();
                                                            },
                                                        )),
                                                    cx,
                                                ))
                                                .child(if self.confirm_rotate_rsa {
                                                    h_flex()
                                                        .w_full()
                                                        .flex_wrap()
                                                        .justify_between()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme.danger)
                                                                .child("Replace privatekey.pem and publickey.pem? Previously patched APKs will need re-patching."),
                                                        )
                                                        .child(
                                                            h_flex()
                                                                .gap_2()
                                                                .child(
                                                                    Button::new("apk-cancel-rsa-btn")
                                                                        .ghost()
                                                                        .xsmall()
                                                                        .label("Cancel")
                                                                        .on_click(cx.listener(
                                                                            |this, _, _, cx| {
                                                                                this.confirm_rotate_rsa =
                                                                                    false;
                                                                                cx.notify();
                                                                            },
                                                                        )),
                                                                )
                                                                .child(
                                                                    Button::new(
                                                                        "apk-confirm-rsa-btn",
                                                                    )
                                                                    .danger()
                                                                    .xsmall()
                                                                    .label("Generate keypair")
                                                                    .disabled(self.busy)
                                                                    .on_click(cx.listener(
                                                                        |this, _, window, cx| {
                                                                            this.generate_user_rsa_keys(
                                                                                window, cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                ),
                                                        )
                                                } else {
                                                    h_flex().justify_start().child(
                                                        Button::new("apk-gen-rsa-btn")
                                                            .outline()
                                                            .xsmall()
                                                            .icon(IconName::Settings)
                                                            .label("Generate own RSA keypair")
                                                            .disabled(self.busy)
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.confirm_rotate_rsa = true;
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                }),
                                        ),
                                )
                            }),
                    )
                    // Single Primary Action Footer
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .pt_3()
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(if self.busy {
                                        self.busy_label
                                    } else if !inspected {
                                        "Choose an APK above to unlock patching."
                                    } else {
                                        "Aligns for Android 15 (16 KB) and signs with your local keystore."
                                    }),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .when(can_adb_install && self.last_patch_report.is_none(), |row| {
                                        row.child(
                                            Button::new("apk-adb-install-footer-btn")
                                                .outline()
                                                .small()
                                                .icon(IconName::Smartphone)
                                                .label("Install via ADB")
                                                .disabled(self.busy)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.install_via_adb(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("apk-patch-run-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::ShieldCheck)
                                            .label(if self.busy {
                                                self.busy_label
                                            } else {
                                                "Patch & Sign APK"
                                            })
                                            .disabled(self.busy || !inspected)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_patch(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_audit_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let tool_items: [(&str, bool); 8] = [
            ("zipalign", self.tools.zipalign.is_some()),
            ("apksigner", self.tools.apksigner.is_some()),
            ("keytool", self.tools.keytool.is_some()),
            ("adb", self.tools.adb.is_some()),
            ("libIdolFestive.so", self.bridge_lib_so.is_some()),
            ("libUnpackIdolFestive.so", self.unpack_lib_so.is_some()),
            ("libmain.so (16 KB shim)", self.main_shim_so.is_some()),
            ("classes2.dex (billing UI)", self.billing_overlay_dex.is_some()),
        ];

        let toolchain_card = v_flex()
            .w_full()
            .min_w_0()
            .p_4()
            .gap_3()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box)
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child("Host toolchain & native bridge artifacts"),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(tool_items.into_iter().map(|(name, ok)| {
                        if ok {
                            Pill::secondary()
                                .small()
                                .child(SharedString::from(format!("{name}: OK")))
                        } else {
                            Pill::warning()
                                .small()
                                .child(SharedString::from(format!("{name}: missing")))
                        }
                    })),
            );

        let Some(info) = self.inspection.clone() else {
            return v_flex()
                .id("apk-audit-scroll")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scrollbar()
                .gap_4()
                .child(
                    v_flex()
                        .w_full()
                        .p_6()
                        .rounded(theme.radius_lg)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.group_box)
                        .items_center()
                        .gap_3()
                        .child(
                            Empty::new().header(
                                EmptyHeader::new()
                                    .media(
                                        EmptyMedia::new()
                                            .with_variant(EmptyMediaVariant::Icon)
                                            .child(Icon::new(IconName::ShieldCheck)),
                                    )
                                    .title(EmptyTitle::new().child("No APK inspected yet"))
                                    .description(EmptyDescription::new().child(
                                        "Choose a source APK to inspect its structure, 16 KB alignment, RSA key, and telemetry URLs.",
                                    )),
                            ),
                        )
                        .child(
                            Button::new("apk-audit-choose-btn")
                                .outline()
                                .small()
                                .icon(IconName::Folder)
                                .label("Choose APK...")
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.browse_source_apk(window, cx);
                                })),
                        ),
                )
                .child(toolchain_card)
                .into_any_element();
        };

        let rsa_status = match info.server_rsa_matches {
            Some(true) => "Matches active server publickey.pem".to_string(),
            Some(false) => "Differs from active server publickey.pem".to_string(),
            None => "No server publickey.pem loaded".to_string(),
        };
        let audit = &info.security_audit;
        let posture_tag = if !audit.stock_klab_firebase_ids_intact {
            Pill::danger().small().child("Third-Party Firebase")
        } else if audit.third_party_telemetry_count == 0 && audit.redirected_telemetry_count > 0 {
            Pill::success().small().child("Offline Hardened")
        } else {
            Pill::warning().small().child("Unredirected Telemetry")
        };

        let mut cat_counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for f in &audit.findings {
            let entry = cat_counts.entry(f.category.clone()).or_insert((0, 0));
            if f.status == "redirected-local" {
                entry.0 += 1;
            } else {
                entry.1 += 1;
            }
        }
        let shown_findings = audit.findings.len().min(10);
        let structure = info.structure.clone();

        let align_summary = if structure.all_arm64_libs_16kb_ready {
            "All arm64-v8a libs are 16 KB aligned".to_string()
        } else {
            let names = structure
                .non_16kb_arm64_libs
                .iter()
                .map(|l| {
                    format!(
                        "{} ({:#x})",
                        l.entry_name.rsplit('/').next().unwrap_or(&l.entry_name),
                        l.min_pt_load_align
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} lib(s) below 16 KB: {}", structure.non_16kb_arm64_libs.len(), names)
        };

        v_flex()
            .id("apk-audit-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .gap_4()
            // 1. Structure & Required Patch Plan
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_4()
                    .gap_3()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.group_box)
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Structure & Required Patch Plan"),
                            )
                            .child(
                                Pill::secondary()
                                    .small()
                                    .child(structure.base_kind_label.clone()),
                            ),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_1p5()
                            .children(structure.action_plan.iter().enumerate().map(|(ix, item)| {
                                let sev_tag = match item.severity.as_str() {
                                    "required" => Pill::danger().small().child("Required"),
                                    "warning" => Pill::warning().small().child("Warning"),
                                    "ok" => Pill::success().small().child("OK"),
                                    _ => Pill::secondary().small().child("Recommended"),
                                };
                                h_flex()
                                    .id(("apk-plan-item", ix))
                                    .min_w_0()
                                    .items_start()
                                    .gap_2p5()
                                    .p_2p5()
                                    .rounded(theme.radius)
                                    .bg(theme.background)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(div().flex_shrink_0().child(sev_tag))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .text_color(theme.foreground)
                                                    .child(item.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(item.detail.clone()),
                                            ),
                                    )
                            })),
                    ),
            )
            // 2. Package & Binary Details
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_4()
                    .gap_3()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child("Package & Binary Metadata"),
                    )
                    .child(
                        DescriptionList::horizontal()
                            .columns(1)
                            .bordered(true)
                            .child(DescriptionItem::new("Region & metadata").value(format!(
                                "{} · IL2CPP v{} · {:.2} MiB ({} entries)",
                                info.detected_region,
                                info.metadata_version,
                                info.apk_size_bytes as f64 / (1024.0 * 1024.0),
                                info.entry_count,
                            )))
                            .child(DescriptionItem::new("Current endpoint").value(format!(
                                "{} (literal #{})",
                                info.current_server_url, info.url_literal_index
                            )))
                            .child(DescriptionItem::new("ABIs & libraries").value(format!(
                                "{} ({} arm64, {} armeabi-v7a, {} Firebase C++)",
                                if structure.abis.is_empty() {
                                    "none".to_string()
                                } else {
                                    structure.abis.join(", ")
                                },
                                structure.arm64_lib_count,
                                structure.armeabi_v7a_lib_count,
                                structure.firebase_cpp_libs.len(),
                            )))
                            .child(DescriptionItem::new("16 KB ELF alignment").value(align_summary))
                            .child(DescriptionItem::new("Private Exchange UI").value(
                                if structure.has_private_billing_overlay {
                                    "Installed (classes2.dex)"
                                } else {
                                    "Not installed (stock Google Play Billing)"
                                },
                            ))
                            .child(DescriptionItem::new("RSA key status").value(rsa_status))
                            .child(DescriptionItem::new("RSA XML SHA-1").value(
                                info.current_rsa_sha1
                                    .unwrap_or_else(|| "Not found".to_string()),
                            ))
                            .child(DescriptionItem::new("Startup key").value(info.startup_key)),
                    ),
            )
            // 3. Telemetry Audit
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p_4()
                    .gap_3()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("Telemetry & Network Audit"),
                            )
                            .child(posture_tag),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{}  ·  {} local / {} third-party DEX endpoints",
                                audit.overall_posture,
                                audit.redirected_telemetry_count,
                                audit.third_party_telemetry_count,
                            )),
                    )
                    .when(!audit.findings.is_empty(), |col| {
                        col.child(
                            v_flex()
                                .min_w_0()
                                .gap_1()
                                .children(
                                    audit
                                        .findings
                                        .iter()
                                        .take(shown_findings)
                                        .enumerate()
                                        .map(|(ix, f)| {
                                            let is_local = f.status == "redirected-local";
                                            h_flex()
                                                .id(("apk-audit-row", ix))
                                                .min_w_0()
                                                .justify_between()
                                                .items_center()
                                                .gap_2()
                                                .px_3()
                                                .py_1p5()
                                                .rounded(theme.radius)
                                                .border_1()
                                                .border_color(theme.border)
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_xs()
                                                        .font_family(theme.mono_font_family.clone())
                                                        .text_color(theme.foreground)
                                                        .truncate()
                                                        .child(f.endpoint.clone()),
                                                )
                                                .child(div().flex_shrink_0().child(if is_local {
                                                    Pill::success().small().child("Local")
                                                } else {
                                                    Pill::warning().small().child("Third-party")
                                                }))
                                        }),
                                ),
                        )
                        .when(audit.findings.len() > shown_findings, |c| {
                            c.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "Showing {} of {} detected endpoints ({}).",
                                        shown_findings,
                                        audit.findings.len(),
                                        cat_counts
                                            .into_iter()
                                            .map(|(k, (l, t))| format!("{}: {}", k, l + t))
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    )),
                            )
                        })
                    }),
            )
            .child(toolchain_card)
            .into_any_element()
    }
}

fn render_option_row(
    title: &'static str,
    desc: &str,
    control: impl IntoElement,
    cx: &Context<ApkPatcherPanel>,
) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap_3()
        .child(
            v_flex()
                .flex_1()
                .min_w(px(200.))
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(desc.to_string()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

fn detect_default_apk(workspace_root: &Path) -> Option<PathBuf> {
    let candidate = workspace_root.join("LLAS_GL_EMBEDDED.apk");
    candidate.exists().then_some(candidate)
}

fn has_apk_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("apk"))
}

fn ensure_apk_extension(path: PathBuf) -> PathBuf {
    if has_apk_extension(&path) {
        path
    } else {
        let mut s = path.into_os_string();
        s.push(".apk");
        PathBuf::from(s)
    }
}

fn file_name_or_full(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| path.display().to_string())
}

fn compact_parent_dir(path: &Path, workspace_root: &Path) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    if let Ok(rel) = parent.strip_prefix(workspace_root) {
        if rel.as_os_str().is_empty() {
            "workspace root".to_string()
        } else {
            format!("{}/", rel.display())
        }
    } else {
        parent.display().to_string()
    }
}

fn suggest_output_apk_path(workspace_root: &Path, source_apk: &Path) -> PathBuf {
    let raw_stem = source_apk
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("LLAS");
    let clean_stem = raw_stem
        .trim_end_matches("-Unpatched")
        .trim_end_matches("_Unpatched")
        .trim_end_matches("-patched")
        .trim_end_matches("_patched");
    let base = if clean_stem.is_empty() {
        "LLAS"
    } else {
        clean_stem
    };
    let candidate = workspace_root.join("backup").join(format!("{}_patched.apk", base));
    if candidate == source_apk {
        workspace_root
            .join("backup")
            .join(format!("{}_repatched.apk", base))
    } else {
        candidate
    }
}

fn summarize_inspection_plan(info: &ApkInspectionReport) -> String {
    let st = &info.structure;
    let align_note = if st.all_arm64_libs_16kb_ready {
        "16 KB aligned"
    } else {
        "needs 16 KB lib cleanup"
    };
    let bridge_note = if st.has_unity_bridge_dex_hook {
        "UnityPlayer bridge hook"
    } else {
        "libmain.so trampoline"
    };
    format!(
        "{}  ·  {}  ·  {}",
        st.base_kind_label, bridge_note, align_note
    )
}

#[cfg(target_os = "linux")]
fn fallback_pick_open_apk(initial_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
    let start_arg = format!("{}/", initial_dir.display());
    if let Ok(out) = Command::new("zenity")
        .args([
            "--file-selection",
            "--title=Select SIFAS APK",
            "--file-filter=Android APK (*.apk) | *.apk *.APK",
            "--file-filter=All files | *",
            &format!("--filename={}", start_arg),
        ])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then(|| PathBuf::from(p)));
        }
        if out.status.code() == Some(1) {
            return Ok(None);
        }
    }
    if let Ok(out) = Command::new("kdialog")
        .args([
            "--getopenfilename",
            &initial_dir.display().to_string(),
            "*.apk|Android APK",
        ])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then(|| PathBuf::from(p)));
        }
        return Ok(None);
    }
    anyhow::bail!("No desktop file picker portal, zenity, or kdialog found on this system")
}

#[cfg(not(target_os = "linux"))]
fn fallback_pick_open_apk(_initial_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
    anyhow::bail!("Native file dialog returned an error")
}

#[cfg(target_os = "linux")]
fn fallback_pick_save_apk(initial_dir: &Path, suggested_name: &str) -> anyhow::Result<Option<PathBuf>> {
    let default_path = initial_dir.join(suggested_name);
    if let Ok(out) = Command::new("zenity")
        .args([
            "--file-selection",
            "--save",
            "--confirm-overwrite",
            "--title=Save Patched APK",
            "--file-filter=Android APK (*.apk) | *.apk",
            &format!("--filename={}", default_path.display()),
        ])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then(|| PathBuf::from(p)));
        }
        if out.status.code() == Some(1) {
            return Ok(None);
        }
    }
    if let Ok(out) = Command::new("kdialog")
        .args([
            "--getsavefilename",
            &default_path.display().to_string(),
            "*.apk|Android APK",
        ])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then(|| PathBuf::from(p)));
        }
        return Ok(None);
    }
    anyhow::bail!("No desktop save dialog portal, zenity, or kdialog found on this system")
}

#[cfg(not(target_os = "linux"))]
fn fallback_pick_save_apk(_initial_dir: &Path, _suggested_name: &str) -> anyhow::Result<Option<PathBuf>> {
    anyhow::bail!("Native save dialog returned an error")
}

impl Render for ApkPatcherPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < window.rem_size() * 68.0;
        let has_src = self.source_apk_path.is_some();
        let can_adb = self.tools.adb.is_some()
            && (self.last_patch_report.is_some() || self.output_apk_path.exists());
        let missing_tools = self.missing_required_tools();
        let subtitle = if missing_tools.is_empty() {
            "Patch, 16 KB align, and sign a SIFAS APK for your server  ·  Toolchain ready"
                .to_string()
        } else {
            format!("Missing host tools: {}", missing_tools.join(", "))
        };

        let header_actions: AnyElement = if compact {
            let entity = cx.entity().downgrade();
            let busy = self.busy;
            Button::new("apk-actions-dropdown")
                .outline()
                .small()
                .icon(IconName::Ellipsis)
                .label("Actions")
                .disabled(busy)
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                    let e_pick = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Choose source APK...")
                            .icon(Icon::new(IconName::Folder))
                            .on_click(move |_, window, cx| {
                                let _ = e_pick.update(cx, |p, cx| p.browse_source_apk(window, cx));
                            }),
                    );
                    if has_src {
                        let e_insp = entity.clone();
                        menu = menu.item(
                            PopupMenuItem::new("Re-inspect APK")
                                .icon(Icon::new(IconName::RefreshCw))
                                .on_click(move |_, window, cx| {
                                    let _ =
                                        e_insp.update(cx, |p, cx| p.inspect_current(window, cx));
                                }),
                        );
                    }
                    if can_adb {
                        let e_adb = entity.clone();
                        menu = menu.separator().item(
                            PopupMenuItem::new("Install via ADB")
                                .icon(Icon::new(IconName::Smartphone))
                                .on_click(move |_, window, cx| {
                                    let _ =
                                        e_adb.update(cx, |p, cx| p.install_via_adb(window, cx));
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        } else {
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .when(has_src, |row| {
                    row.child(
                        Button::new("apk-reinspect-btn")
                            .outline()
                            .small()
                            .icon(IconName::RefreshCw)
                            .label("Re-inspect")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.inspect_current(window, cx);
                            })),
                    )
                })
                .when(can_adb, |row| {
                    row.child(
                        Button::new("apk-header-adb-btn")
                            .outline()
                            .small()
                            .icon(IconName::Smartphone)
                            .label("Install via ADB")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.install_via_adb(window, cx);
                            })),
                    )
                })
                .into_any_element()
        };

        let audit_tab_label = match self.inspection.as_ref() {
            Some(info) => format!("Inspection & Audit ({})", info.structure.action_plan.len()),
            None => "Inspection & Audit".to_string(),
        };

        let body = match self.active_tab {
            ApkTab::Patch => self.render_patch_tab(cx),
            ApkTab::Audit => self.render_audit_tab(cx),
        };
        let theme = cx.theme();

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_6()
            .gap_4()
            // Uniform Pinned Page Header
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .justify_between()
                    .items_center()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child("APK Patcher"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(if missing_tools.is_empty() {
                                        theme.muted_foreground
                                    } else {
                                        theme.warning
                                    })
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child(header_actions),
            )
            // Pinned Section Tabs
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        TabBar::new("apk-main-tabs")
                            .segmented()
                            .w_full()
                            .min_w_0()
                            .menu(true)
                            .selected_index(self.active_tab.to_ix())
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.active_tab = ApkTab::from_ix(*ix);
                                cx.notify();
                            }))
                            .child(Tab::new().label("Patch APK"))
                            .child(Tab::new().label(audit_tab_label)),
                    ),
            )
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{ensure_apk_extension, has_apk_extension, suggest_output_apk_path};
    use std::path::PathBuf;

    #[test]
    fn suggests_distinct_output_apk_path_under_backup() {
        let ws = PathBuf::from("/tmp/idolfestive-ws");
        let stock = ws.join("Love+Live!+All+Stars_3.12.0_APKPure-Unpatched.apk");
        let out = suggest_output_apk_path(&ws, &stock);
        assert_eq!(
            out,
            ws.join("backup/Love+Live!+All+Stars_3.12.0_APKPure_patched.apk")
        );
        assert_ne!(out, stock);

        let same = ws.join("backup/LLAS_patched.apk");
        let out2 = suggest_output_apk_path(&ws, &same);
        assert_ne!(out2, same);
        assert!(has_apk_extension(&out2));
    }

    #[test]
    fn ensures_apk_extension_for_save_dialog_paths() {
        assert_eq!(
            ensure_apk_extension(PathBuf::from("/tmp/my_build")),
            PathBuf::from("/tmp/my_build.apk")
        );
        assert_eq!(
            ensure_apk_extension(PathBuf::from("/tmp/my_build.APK")),
            PathBuf::from("/tmp/my_build.APK")
        );
    }
}
