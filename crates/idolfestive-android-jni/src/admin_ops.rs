use anyhow::{Context, Result};
use idolfestive_clientdb::{
    ApkInspectionReport, ApkPatchReport, ApkPatchRequest, build_bridge_config_json,
    inspect_apk_with_workspace, patch_apk_unsigned_aligned,
};
use idolfestive_core::{RsaKeyPairGenerationReport, RsaKeys, RuntimeConfig};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct AndroidApkPatchParams {
    pub source_apk: String,
    pub output_apk: String,
    pub workspace_root: String,
    pub new_server_url: String,
    #[serde(default)]
    pub server_public_key_pem: Option<String>,
    #[serde(default = "default_true")]
    pub replace_rsa_key: bool,
    #[serde(default = "default_true")]
    pub strip_embedded_server_zip: bool,
    #[serde(default = "default_true")]
    pub strip_stock_incompatible_libs: bool,
    #[serde(default = "default_true")]
    pub apply_stock_delta: bool,
    #[serde(default = "default_true")]
    pub redirect_telemetry_to_server: bool,
    #[serde(default = "default_true")]
    pub inject_rust_bridge: bool,
    #[serde(default)]
    pub bridge_lib_so: Option<String>,
    #[serde(default)]
    pub unpack_lib_so: Option<String>,
    #[serde(default)]
    pub main_shim_so: Option<String>,
    #[serde(default)]
    pub inject_billing_overlay: bool,
    #[serde(default)]
    pub billing_overlay_dex: Option<String>,
}

fn default_true() -> bool {
    true
}

pub fn set_webadmin_password(
    workspace_root: &Path,
    username: &str,
    new_password: &str,
) -> Result<()> {
    let cfg_path = workspace_root.join("config.json");
    let mut cfg = RuntimeConfig::load_or_create(&cfg_path)?;
    cfg.set_web_admin_credentials(username, new_password)?;
    cfg.save(&cfg_path)
}

pub fn clear_webadmin_password(workspace_root: &Path) -> Result<()> {
    let cfg_path = workspace_root.join("config.json");
    let mut cfg = RuntimeConfig::load_or_create(&cfg_path)?;
    cfg.clear_web_admin_credentials();
    cfg.save(&cfg_path)
}

pub fn generate_rsa_keys(
    workspace_root: &Path,
    key_bits: usize,
) -> Result<RsaKeyPairGenerationReport> {
    RsaKeys::generate_and_save(
        &workspace_root.join("privatekey.pem"),
        &workspace_root.join("publickey.pem"),
        key_bits,
    )
}

pub fn inspect_apk_for_android(
    apk_path: &Path,
    workspace_root: &Path,
    public_key_pem: Option<&Path>,
) -> Result<ApkInspectionReport> {
    let fallback_pem = workspace_root.join("publickey.pem");
    let effective_pem = public_key_pem.or_else(|| fallback_pem.is_file().then_some(&fallback_pem));
    inspect_apk_with_workspace(apk_path, effective_pem, Some(workspace_root))
}

pub fn patch_apk_for_android(params: AndroidApkPatchParams) -> Result<ApkPatchReport> {
    let workspace_root = PathBuf::from(params.workspace_root.trim());
    let pub_pem = params
        .server_public_key_pem
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let p = workspace_root.join("publickey.pem");
            p.is_file().then_some(p)
        });

    let req = ApkPatchRequest {
        source_apk: PathBuf::from(params.source_apk),
        output_apk: PathBuf::from(params.output_apk),
        workspace_root,
        new_server_url: params.new_server_url.clone(),
        server_public_key_pem: pub_pem,
        replace_rsa_key: params.replace_rsa_key,
        strip_embedded_server_zip: params.strip_embedded_server_zip,
        strip_stock_incompatible_libs: params.strip_stock_incompatible_libs,
        apply_stock_delta: params.apply_stock_delta,
        redirect_telemetry_to_server: params.redirect_telemetry_to_server,
        inject_rust_bridge: params.inject_rust_bridge,
        bridge_lib_so: params.bridge_lib_so.filter(|s| !s.trim().is_empty()).map(PathBuf::from),
        unpack_lib_so: params.unpack_lib_so.filter(|s| !s.trim().is_empty()).map(PathBuf::from),
        main_shim_so: params.main_shim_so.filter(|s| !s.trim().is_empty()).map(PathBuf::from),
        bridge_config_json: if params.inject_rust_bridge {
            Some(build_bridge_config_json(&params.new_server_url))
        } else {
            None
        },
        inject_billing_overlay: params.inject_rust_bridge && params.inject_billing_overlay,
        billing_overlay_dex: params
            .billing_overlay_dex
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from),
    };

    patch_apk_unsigned_aligned(&req).context("Android on-device APK patching failed")
}
