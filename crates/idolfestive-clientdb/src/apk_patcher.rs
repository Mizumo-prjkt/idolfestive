use crate::dex_telemetry::{
    ApkSecurityAudit, audit_apk_telemetry, dex_has_private_billing_overlay, patch_dex_telemetry,
    rename_dex_unity_bridge_class,
};
use crate::stock_delta::{StockDeltaManifest, apply_file_delta, load_stock_delta_manifests};
use anyhow::{Context, Result, bail};
use idolfestive_core::RsaKeys;
use idolfestive_core::config::{GL_STARTUP_KEY, JP_STARTUP_KEY};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde::{Deserialize, Serialize};
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::Sha256;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use tracing::info;

pub const IL2CPP_METADATA_ENTRY: &str = "assets/bin/Data/Managed/Metadata/global-metadata.dat";
const IL2CPP_MAGIC: u32 = 0xFAB1_1BAF;
const EMBEDDED_SERVER_ARCHIVE: &str = "assets/idolfestive.zip";
const EMBEDDED_SERVER_VERSION: &str = "assets/version.txt";
const EMBEDDED_SERVER_LIB_SUFFIX: &str = "libIdolFestive.so";
pub const BRIDGE_CONFIG_ASSET: &str = "assets/idolfestive_bridge.json";
pub const BILLING_OVERLAY_DEX_REL_PATH: &str = "android/billing-overlay/classes2.dex";
pub const ARM64_IDOLFESTIVE_SO_ENTRY: &str = "lib/arm64-v8a/libIdolFestive.so";
pub const ARM64_UNPACK_SO_ENTRY: &str = "lib/arm64-v8a/libUnpackIdolFestive.so";
pub const ARM64_MAIN_SO_ENTRY: &str = "lib/arm64-v8a/libmain.so";
pub const ARM64_MAIN_ORIG_SO_ENTRY: &str = "lib/arm64-v8a/libmain_orig.so";
pub const ARM64_IL2CPP_SO_ENTRY: &str = "lib/arm64-v8a/libil2cpp.so";
pub const ARM64_UNITY_SO_ENTRY: &str = "lib/arm64-v8a/libunity.so";
pub const ARM64_PENGUIN_SO_ENTRY: &str = "lib/arm64-v8a/libPenguin.so";
pub const DEFAULT_BRIDGE_LISTEN_URL: &str = "http://127.0.0.1:18088";
const ANDROID_15_MIN_PAGE_ALIGN: u64 = 0x4000;

const ZIP_LFH_SIG: u32 = 0x0403_4B50;
const ZIP_CDH_SIG: u32 = 0x0201_4B50;
const ZIP_EOCD_SIG: u32 = 0x0605_4B50;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostSigningTools {
    pub zipalign: Option<PathBuf>,
    pub apksigner: Option<PathBuf>,
    pub keytool: Option<PathBuf>,
    pub adb: Option<PathBuf>,
}

impl HostSigningTools {
    pub fn detect() -> Self {
        Self {
            zipalign: find_in_path("zipalign"),
            apksigner: find_in_path("apksigner"),
            keytool: find_in_path("keytool"),
            adb: find_in_path("adb"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApkBaseKind {
    StockOfficial,
    PrePatchedEmbedded,
    PrePatchedExternal,
    UnknownCustom,
}

impl ApkBaseKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::StockOfficial => "Stock Official APK (Unpatched)",
            Self::PrePatchedEmbedded => "Pre-Patched Embedded Server APK",
            Self::PrePatchedExternal => "Pre-Patched External / Rust-Bridge APK",
            Self::UnknownCustom => "Custom / Unrecognized SIFAS APK",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeLibAlignmentInfo {
    pub entry_name: String,
    pub min_pt_load_align: u64,
    pub size_bytes: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApkActionPlanItem {
    /// One of: "required", "recommended", "warning", "ok"
    pub severity: String,
    pub code: String,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApkStructureReport {
    pub base_kind: ApkBaseKind,
    pub base_kind_label: String,
    pub abis: Vec<String>,
    pub has_armeabi_v7a: bool,
    pub armeabi_v7a_lib_count: usize,
    pub firebase_cpp_libs: Vec<String>,
    pub has_unity_bridge_dex_hook: bool,
    pub has_libmain_trampoline: bool,
    pub has_rust_bridge_config: bool,
    pub has_private_billing_overlay: bool,
    pub libil2cpp_sha256: Option<String>,
    pub libunity_sha256: Option<String>,
    pub libpenguin_alignment: Option<u64>,
    pub arm64_lib_count: usize,
    pub non_16kb_arm64_libs: Vec<NativeLibAlignmentInfo>,
    pub all_arm64_libs_16kb_ready: bool,
    /// One of: "already_patched", "stock_delta_ready", "stock_delta_missing", "unknown"
    pub eos_crash_patch_status: String,
    pub matched_stock_delta_id: Option<String>,
    pub matched_stock_delta_path: Option<PathBuf>,
    pub matched_stock_delta_summary: Option<String>,
    /// One of: "libmain_trampoline", "unity_dex_hook", "direct_url"
    pub recommended_bridge_mode: String,
    pub action_plan: Vec<ApkActionPlanItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApkInspectionReport {
    pub apk_path: PathBuf,
    pub apk_size_bytes: u64,
    pub entry_count: usize,
    pub metadata_version: u32,
    pub detected_region: String,
    pub startup_key: String,
    pub current_server_url: String,
    pub url_literal_index: usize,
    pub current_rsa_xml: Option<String>,
    pub rsa_literal_index: Option<usize>,
    pub current_rsa_sha1: Option<String>,
    pub server_rsa_matches: Option<bool>,
    pub has_embedded_server_zip: bool,
    pub has_embedded_server_lib: bool,
    pub structure: ApkStructureReport,
    pub security_audit: ApkSecurityAudit,
    pub tools: HostSigningTools,
}

#[derive(Debug, Clone)]
pub struct ApkPatchRequest {
    pub source_apk: PathBuf,
    pub output_apk: PathBuf,
    pub workspace_root: PathBuf,
    pub new_server_url: String,
    pub server_public_key_pem: Option<PathBuf>,
    pub replace_rsa_key: bool,
    pub strip_embedded_server_zip: bool,
    /// Strips legacy 32-bit `lib/armeabi-v7a/*`, `libFirebaseCpp*.so`, and `libMaxVertexUniformUtility.so`
    /// so stock APKs become ARM64-only and 16 KB page-size compliant for Android 15.
    pub strip_stock_incompatible_libs: bool,
    /// Applies a matching SHA-256-verified `android/stock_patches/*.delta.json` (EOS screen + Unity crash fix)
    /// when patching an unpatched stock 3.12.0 APK.
    pub apply_stock_delta: bool,
    pub redirect_telemetry_to_server: bool,
    /// When true, injects our slim Rust bridge `libIdolFestive.so` + `assets/idolfestive_bridge.json`
    /// (via `UnityPlayer` DEX hook on pre-patched APKs or `libmain.so` trampoline on stock APKs)
    /// and points `global-metadata.dat` at `http://127.0.0.1:18088`.
    pub inject_rust_bridge: bool,
    pub bridge_lib_so: Option<PathBuf>,
    pub unpack_lib_so: Option<PathBuf>,
    pub main_shim_so: Option<PathBuf>,
    pub bridge_config_json: Option<String>,
    /// Injects the clean-room Material 3 Private Exchange overlay (`classes2.dex`) and renames
    /// stock `com.klab.jackpot.billing.UnityBridge` in `classes.dex` so Shop & All Stars Pass
    /// purchases run through the local Rust bridge using in-game currency.
    pub inject_billing_overlay: bool,
    pub billing_overlay_dex: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApkPatchReport {
    pub output_apk: PathBuf,
    pub output_size_bytes: u64,
    pub detected_base_kind: ApkBaseKind,
    pub previous_server_url: String,
    pub new_server_url: String,
    pub rsa_key_updated: bool,
    pub relocated_string_table: bool,
    pub applied_stock_delta_id: Option<String>,
    pub stripped_embedded_zip: bool,
    pub stripped_stock_libs_count: usize,
    pub injected_rust_bridge: bool,
    pub injected_billing_overlay: bool,
    pub bridge_injection_mode: String,
    pub redirected_telemetry_urls: usize,
    pub aligned: bool,
    pub signed: bool,
    pub verified: bool,
    pub output_16kb_ready: bool,
    pub elapsed_ms: f64,
}

/// Locates prebuilt Android ARM64 `libIdolFestive.so` and `libUnpackIdolFestive.so` in the workspace.
pub fn detect_rust_bridge_artifacts(workspace_root: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let idolfestive_candidates = [
        workspace_root.join("android/arm64-v8a/libIdolFestive.so"),
        workspace_root.join("target/aarch64-linux-android/release/libIdolFestive.so"),
        workspace_root.join("target/aarch64-linux-android/debug/libIdolFestive.so"),
    ];
    let unpack_candidates = [
        workspace_root.join("android/arm64-v8a/libUnpackIdolFestive.so"),
        workspace_root.join("target/aarch64-linux-android/release/libUnpackIdolFestive.so"),
        workspace_root.join("target/aarch64-linux-android/debug/libUnpackIdolFestive.so"),
    ];
    let idolfestive = idolfestive_candidates.into_iter().find(|p| p.is_file());
    let unpack = unpack_candidates.into_iter().find(|p| p.is_file());
    (idolfestive, unpack)
}

/// Locates the prebuilt Android ARM64 `libmain.so` trampoline used to load `libIdolFestive.so`
/// cleanly on unpatched stock APKs without modifying `classes.dex` or `AndroidManifest.xml`.
pub fn detect_rust_main_shim(workspace_root: &Path) -> Option<PathBuf> {
    let candidates = [
        workspace_root.join("android/arm64-v8a/libmain.so"),
        workspace_root.join("target/aarch64-linux-android/release/libmain.so"),
        workspace_root.join("target/aarch64-linux-android/debug/libmain.so"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// Locates the prebuilt Android Private Exchange Material 3 overlay DEX (`classes2.dex`).
pub fn detect_billing_overlay_dex(workspace_root: &Path) -> Option<PathBuf> {
    let candidate = workspace_root.join(BILLING_OVERLAY_DEX_REL_PATH);
    candidate.is_file().then_some(candidate)
}

/// Discovers candidate `.apk` files in the workspace root and `backup/` for quick selection.
pub fn discover_workspace_apks(workspace_root: &Path) -> Vec<PathBuf> {
    let search_dirs = [workspace_root.to_path_buf(), workspace_root.join("backup")];
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in search_dirs {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("apk"))
                    && !p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.contains(".tmp.apk"))
            })
            .collect();
        entries.sort();
        for p in entries {
            let key = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            if seen.insert(key) {
                found.push(p);
            }
        }
    }
    found
}

/// Builds a default `idolfestive_bridge.json` payload from one or more comma/newline-separated server URLs.
pub fn build_bridge_config_json(raw_urls: &str) -> String {
    let mut endpoints = Vec::new();
    for (idx, piece) in raw_urls
        .split([',', '\n', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        let clean = piece.trim_end_matches('/');
        if !(clean.starts_with("http://") || clean.starts_with("https://")) {
            continue;
        }
        if endpoints
            .iter()
            .any(|e: &serde_json::Value| e["url"].as_str().is_some_and(|u| u.eq_ignore_ascii_case(clean)))
        {
            continue;
        }
        let name = if clean.contains("127.0.0.1") || clean.contains("localhost") {
            "Termux / Local Server".to_string()
        } else {
            format!("Server {}", idx + 1)
        };
        endpoints.push(serde_json::json!({
            "id": format!("srv_{}", idx + 1),
            "name": name,
            "url": clean,
            "cdn_url": null,
            "enabled": true,
        }));
    }
    if endpoints.is_empty() {
        endpoints.push(serde_json::json!({
            "id": "termux_local",
            "name": "Termux / Local Server",
            "url": "http://127.0.0.1:8080",
            "cdn_url": null,
            "enabled": true,
        }));
    }
    serde_json::to_string_pretty(&serde_json::json!({
        "listen_addr": "127.0.0.1:18088",
        "endpoints": endpoints,
        "pinned_endpoint_id": null,
        "probe_timeout_ms": 1500,
        "request_timeout_ms": 15000,
        "block_telemetry": true,
        "show_toast_notifications": true,
        "disconnect_title": "Server Connection Lost",
        "lan_auto_seek": true,
        "lan_discovery_port": 18089,
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

#[derive(Debug, Clone)]
struct ZipCdEntry {
    name: String,
    version_made_by: u16,
    version_needed: u16,
    flags: u16,
    method: u16,
    mod_time: u16,
    mod_date: u16,
    crc32: u32,
    comp_size: u32,
    uncomp_size: u32,
    int_attr: u16,
    ext_attr: u32,
    local_header_offset: u32,
}

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let suffixes: &[&str] = &["", ".exe", ".bat", ".cmd"];
    #[cfg(not(windows))]
    let suffixes: &[&str] = &[""];

    for dir in std::env::split_paths(&path_var) {
        for suffix in suffixes {
            let candidate = if suffix.is_empty() {
                dir.join(bin)
            } else {
                dir.join(format!("{bin}{suffix}"))
            };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn read_u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn write_u16_le(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn write_u32_le(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn read_zip_central_directory(file: &mut File) -> Result<Vec<ZipCdEntry>> {
    let file_len = file.metadata()?.len();
    if file_len < 22 {
        bail!("file is too small to be a valid APK/ZIP archive");
    }
    let tail_len = file_len.min(65_557) as usize;
    let tail_start = file_len - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)?;

    let mut eocd_pos = None;
    for pos in (0..=tail_len - 22).rev() {
        if read_u32_le(&tail, pos) == ZIP_EOCD_SIG {
            let comment_len = read_u16_le(&tail, pos + 20) as usize;
            if pos + 22 + comment_len == tail_len {
                eocd_pos = Some(pos);
                break;
            }
        }
    }
    let eocd_pos = eocd_pos.context("ZIP End-of-Central-Directory record not found")?;
    let entry_count = read_u16_le(&tail, eocd_pos + 10) as usize;
    let cd_size = read_u32_le(&tail, eocd_pos + 12) as usize;
    let cd_offset = read_u32_le(&tail, eocd_pos + 16) as u64;
    if entry_count == 0xFFFF || cd_offset == 0xFFFF_FFFF {
        bail!("ZIP64 archives are not supported by the APK patcher");
    }

    file.seek(SeekFrom::Start(cd_offset))?;
    let mut cd_buf = vec![0u8; cd_size];
    file.read_exact(&mut cd_buf)?;

    let mut entries = Vec::with_capacity(entry_count);
    let mut cursor = 0usize;
    while cursor + 46 <= cd_buf.len() {
        if read_u32_le(&cd_buf, cursor) != ZIP_CDH_SIG {
            bail!("corrupt ZIP Central Directory entry at offset {}", cursor);
        }
        let version_made_by = read_u16_le(&cd_buf, cursor + 4);
        let version_needed = read_u16_le(&cd_buf, cursor + 6);
        let flags = read_u16_le(&cd_buf, cursor + 8);
        let method = read_u16_le(&cd_buf, cursor + 10);
        let mod_time = read_u16_le(&cd_buf, cursor + 12);
        let mod_date = read_u16_le(&cd_buf, cursor + 14);
        let crc32 = read_u32_le(&cd_buf, cursor + 16);
        let comp_size = read_u32_le(&cd_buf, cursor + 20);
        let uncomp_size = read_u32_le(&cd_buf, cursor + 24);
        let name_len = read_u16_le(&cd_buf, cursor + 28) as usize;
        let extra_len = read_u16_le(&cd_buf, cursor + 30) as usize;
        let comment_len = read_u16_le(&cd_buf, cursor + 32) as usize;
        let int_attr = read_u16_le(&cd_buf, cursor + 36);
        let ext_attr = read_u32_le(&cd_buf, cursor + 38);
        let local_header_offset = read_u32_le(&cd_buf, cursor + 42);

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        if name_end + extra_len + comment_len > cd_buf.len() {
            bail!("truncated ZIP Central Directory entry");
        }
        let name = String::from_utf8_lossy(&cd_buf[name_start..name_end]).into_owned();
        entries.push(ZipCdEntry {
            name,
            version_made_by,
            version_needed,
            flags,
            method,
            mod_time,
            mod_date,
            crc32,
            comp_size,
            uncomp_size,
            int_attr,
            ext_attr,
            local_header_offset,
        });
        cursor = name_end + extra_len + comment_len;
    }

    Ok(entries)
}

fn entry_data_offset(file: &mut File, entry: &ZipCdEntry) -> Result<u64> {
    file.seek(SeekFrom::Start(entry.local_header_offset as u64))?;
    let mut lfh = [0u8; 30];
    file.read_exact(&mut lfh)?;
    if read_u32_le(&lfh, 0) != ZIP_LFH_SIG {
        bail!(
            "invalid ZIP Local File Header for '{}' at offset {}",
            entry.name,
            entry.local_header_offset
        );
    }
    let name_len = read_u16_le(&lfh, 26) as u64;
    let extra_len = read_u16_le(&lfh, 28) as u64;
    Ok(entry.local_header_offset as u64 + 30 + name_len + extra_len)
}

fn extract_entry_prefix(file: &mut File, entry: &ZipCdEntry, max_bytes: usize) -> Result<Vec<u8>> {
    let data_off = entry_data_offset(file, entry)?;
    file.seek(SeekFrom::Start(data_off))?;
    let mut raw_stream = file.take(entry.comp_size as u64);
    let mut out = vec![0u8; max_bytes.min(entry.uncomp_size as usize)];
    let mut read_total = 0usize;
    match entry.method {
        0 => {
            while read_total < out.len() {
                let n = raw_stream.read(&mut out[read_total..])?;
                if n == 0 {
                    break;
                }
                read_total += n;
            }
        }
        8 => {
            let mut decoder = DeflateDecoder::new(raw_stream);
            while read_total < out.len() {
                let n = decoder.read(&mut out[read_total..])?;
                if n == 0 {
                    break;
                }
                read_total += n;
            }
        }
        other => bail!(
            "unsupported ZIP compression method {} for {}",
            other,
            entry.name
        ),
    }
    out.truncate(read_total);
    Ok(out)
}

fn hash_entry_sha256_streaming(file: &mut File, entry: &ZipCdEntry) -> Result<String> {
    let data_off = entry_data_offset(file, entry)?;
    file.seek(SeekFrom::Start(data_off))?;
    let raw_stream = file.take(entry.comp_size as u64);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    match entry.method {
        0 => {
            let mut r = raw_stream;
            loop {
                let n = r.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
        }
        8 => {
            let mut decoder = DeflateDecoder::new(raw_stream);
            loop {
                let n = decoder.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
        }
        other => bail!(
            "unsupported ZIP compression method {} for {}",
            other,
            entry.name
        ),
    }
    Ok(hex::encode(hasher.finalize()))
}

fn parse_elf64_min_pt_load_align(prefix: &[u8]) -> Option<u64> {
    if prefix.len() < 64 || &prefix[0..4] != b"\x7fELF" || prefix[4] != 2 || prefix[5] != 1 {
        return None;
    }
    let e_phoff = u64::from_le_bytes(prefix[32..40].try_into().ok()?) as usize;
    let e_phentsize = read_u16_le(prefix, 54) as usize;
    let e_phnum = read_u16_le(prefix, 56) as usize;
    if e_phentsize < 56 {
        return None;
    }
    let mut min_align: Option<u64> = None;
    for i in 0..e_phnum {
        let off = e_phoff.saturating_add(i.saturating_mul(e_phentsize));
        if off + 56 > prefix.len() {
            break;
        }
        let p_type = read_u32_le(prefix, off);
        if p_type == 1 {
            // PT_LOAD
            let p_align = u64::from_le_bytes(prefix[off + 48..off + 56].try_into().ok()?);
            if p_align > 0 {
                min_align = Some(match min_align {
                    Some(prev) => prev.min(p_align),
                    None => p_align,
                });
            }
        }
    }
    min_align
}

fn is_stock_incompatible_lib_entry(name: &str) -> bool {
    if name.starts_with("lib/armeabi-v7a/") {
        return true;
    }
    if let Some(file_name) = name.strip_prefix("lib/arm64-v8a/") {
        return file_name.starts_with("libFirebaseCpp")
            || file_name == "libMaxVertexUniformUtility.so";
    }
    false
}

fn dex_has_unity_bridge_hooks(dex_slices: &[&[u8]]) -> bool {
    dex_slices.iter().any(|dex| {
        dex.windows(b"idolfestiveAlert".len())
            .any(|w| w == b"idolfestiveAlert")
            && dex
                .windows(b"unpackIdolFestive".len())
                .any(|w| w == b"unpackIdolFestive")
    })
}

fn extract_entry_bytes(file: &mut File, entry: &ZipCdEntry) -> Result<Vec<u8>> {
    let data_off = entry_data_offset(file, entry)?;
    file.seek(SeekFrom::Start(data_off))?;
    let mut raw = vec![0u8; entry.comp_size as usize];
    file.read_exact(&mut raw)?;

    match entry.method {
        0 => Ok(raw),
        8 => {
            let mut decoder = DeflateDecoder::new(&raw[..]);
            let mut out = Vec::with_capacity(entry.uncomp_size as usize);
            decoder.read_to_end(&mut out)?;
            Ok(out)
        }
        other => bail!("unsupported ZIP compression method {} for {}", other, entry.name),
    }
}

fn is_apk_signature_entry(name: &str) -> bool {
    if !name.starts_with("META-INF/") {
        return false;
    }
    let upper = name.to_ascii_uppercase();
    upper == "META-INF/MANIFEST.MF"
        || upper.ends_with(".SF")
        || upper.ends_with(".RSA")
        || upper.ends_with(".DSA")
        || upper.ends_with(".EC")
}

struct MetadataLiterals {
    version: u32,
    detected_region: String,
    startup_key: String,
    url_literal_index: usize,
    current_server_url: String,
    rsa_literal_index: Option<usize>,
    current_rsa_xml: Option<String>,
}

fn parse_il2cpp_metadata_literals(data: &[u8]) -> Result<MetadataLiterals> {
    if data.len() < 24 {
        bail!("global-metadata.dat is truncated ({} bytes)", data.len());
    }
    let magic = read_u32_le(data, 0);
    if magic != IL2CPP_MAGIC {
        bail!(
            "unexpected IL2CPP global-metadata.dat magic {:#x} (expected {:#x})",
            magic,
            IL2CPP_MAGIC
        );
    }
    let version = read_u32_le(data, 4);
    let sl_off = read_u32_le(data, 8) as usize;
    let sl_size = read_u32_le(data, 12) as usize;
    let sld_off = read_u32_le(data, 16) as usize;
    let sld_size = read_u32_le(data, 20) as usize;

    if sl_off + sl_size > data.len() || sld_off + sld_size > data.len() {
        bail!("IL2CPP string literal table bounds exceed file size");
    }

    let gl_key = std::str::from_utf8(GL_STARTUP_KEY).unwrap_or("");
    let jp_key = std::str::from_utf8(JP_STARTUP_KEY).unwrap_or("");

    let literal_count = sl_size / 8;
    let mut detected: Option<(String, String, usize, String)> = None;
    let mut rsa_hit: Option<(usize, String)> = None;

    for i in 0..literal_count {
        let len = read_u32_le(data, sl_off + i * 8) as usize;
        let idx = read_u32_le(data, sl_off + i * 8 + 4) as usize;
        let start = sld_off + idx;
        let end = start + len;
        if end > data.len() {
            continue;
        }
        let Ok(s) = std::str::from_utf8(&data[start..end]) else {
            continue;
        };

        if (s == gl_key || s == jp_key) && i > 0 {
            let prev_len = read_u32_le(data, sl_off + (i - 1) * 8) as usize;
            let prev_idx = read_u32_le(data, sl_off + (i - 1) * 8 + 4) as usize;
            let prev_start = sld_off + prev_idx;
            let prev_end = prev_start + prev_len;
            if prev_end <= data.len()
                && let Ok(prev_str) = std::str::from_utf8(&data[prev_start..prev_end])
                && (prev_str.starts_with("http://") || prev_str.starts_with("https://"))
            {
                let region = if s == gl_key { "GL" } else { "JP" };
                detected = Some((
                    region.to_string(),
                    s.to_string(),
                    i - 1,
                    prev_str.to_string(),
                ));
            }
        }

        if rsa_hit.is_none()
            && len >= 100
            && s.starts_with("<RSAKeyValue><Modulus>")
            && s.ends_with("</RSAKeyValue>")
        {
            rsa_hit = Some((i, s.to_string()));
        }
    }

    let (detected_region, startup_key, url_literal_index, current_server_url) = detected.context(
        "could not locate SIFAS startup key and API URL literal in global-metadata.dat",
    )?;

    Ok(MetadataLiterals {
        version,
        detected_region,
        startup_key,
        url_literal_index,
        current_server_url,
        rsa_literal_index: rsa_hit.as_ref().map(|(i, _)| *i),
        current_rsa_xml: rsa_hit.map(|(_, s)| s),
    })
}

/// Patches the SIFAS API URL and optional RSA XML public key inside IL2CPP `global-metadata.dat`.
/// Writes in place when replacements fit existing slots, or relocates `stringLiteralData` to the
/// end of the file when a longer URL is requested so all other IL2CPP section offsets stay intact.
pub fn patch_il2cpp_metadata(
    original: &[u8],
    new_server_url: &str,
    new_rsa_xml: Option<&str>,
) -> Result<(Vec<u8>, bool, bool)> {
    let new_url = new_server_url.trim().trim_end_matches('/');
    if !new_url.starts_with("http://") && !new_url.starts_with("https://") {
        bail!("server URL must start with http:// or https:// (got '{}')", new_url);
    }

    let info = parse_il2cpp_metadata_literals(original)?;
    let sl_off = read_u32_le(original, 8) as usize;
    let old_sld_off = read_u32_le(original, 16) as usize;
    let old_sld_size = read_u32_le(original, 20) as usize;

    let mut replacements: Vec<(usize, Vec<u8>)> = vec![(info.url_literal_index, new_url.as_bytes().to_vec())];
    let mut rsa_updated = false;
    if let (Some(rsa_xml), Some(rsa_idx)) = (new_rsa_xml, info.rsa_literal_index) {
        replacements.push((rsa_idx, rsa_xml.as_bytes().to_vec()));
        rsa_updated = true;
    }

    let needs_relocation = replacements.iter().any(|(lit_idx, bytes)| {
        let old_len = read_u32_le(original, sl_off + lit_idx * 8) as usize;
        bytes.len() > old_len
    });

    let mut out = original.to_vec();
    if !needs_relocation {
        for (lit_idx, bytes) in &replacements {
            let old_len = read_u32_le(&out, sl_off + lit_idx * 8) as usize;
            let data_idx = read_u32_le(&out, sl_off + lit_idx * 8 + 4) as usize;
            let start = old_sld_off + data_idx;
            out[start..start + bytes.len()].copy_from_slice(bytes);
            for b in &mut out[start + bytes.len()..start + old_len] {
                *b = 0;
            }
            write_u32_le(&mut out, sl_off + lit_idx * 8, bytes.len() as u32);
        }
        return Ok((out, rsa_updated, false));
    }

    // Relocate stringLiteralData to the end of global-metadata.dat so longer URLs never collide
    // with subsequent IL2CPP metadata sections.
    while out.len() % 4 != 0 {
        out.push(0);
    }
    let new_sld_off = out.len();
    out.extend_from_slice(&original[old_sld_off..old_sld_off + old_sld_size]);

    for (lit_idx, bytes) in &replacements {
        let new_data_idx = out.len() - new_sld_off;
        out.extend_from_slice(bytes);
        write_u32_le(&mut out, sl_off + lit_idx * 8, bytes.len() as u32);
        write_u32_le(&mut out, sl_off + lit_idx * 8 + 4, new_data_idx as u32);
    }

    let new_sld_size = out.len() - new_sld_off;
    write_u32_le(&mut out, 16, new_sld_off as u32);
    write_u32_le(&mut out, 20, new_sld_size as u32);

    Ok((out, rsa_updated, true))
}

pub fn inspect_apk(
    apk_path: &Path,
    server_public_key_pem: Option<&Path>,
) -> Result<ApkInspectionReport> {
    inspect_apk_with_workspace(apk_path, server_public_key_pem, None)
}

pub fn inspect_apk_with_workspace(
    apk_path: &Path,
    server_public_key_pem: Option<&Path>,
    workspace_root: Option<&Path>,
) -> Result<ApkInspectionReport> {
    let mut file =
        File::open(apk_path).with_context(|| format!("failed to open APK {}", apk_path.display()))?;
    let apk_size_bytes = file.metadata()?.len();
    let entries = read_zip_central_directory(&mut file)?;

    let meta_entry = entries
        .iter()
        .find(|e| e.name == IL2CPP_METADATA_ENTRY)
        .with_context(|| {
            format!(
                "APK does not contain {} (not a Unity IL2CPP SIFAS APK)",
                IL2CPP_METADATA_ENTRY
            )
        })?
        .clone();

    let has_embedded_server_zip = entries.iter().any(|e| e.name == EMBEDDED_SERVER_ARCHIVE);
    let has_embedded_server_lib = entries
        .iter()
        .any(|e| e.name.ends_with(EMBEDDED_SERVER_LIB_SUFFIX));
    let has_libmain_trampoline = entries.iter().any(|e| e.name == ARM64_MAIN_ORIG_SO_ENTRY);
    let has_rust_bridge_config = entries.iter().any(|e| e.name == BRIDGE_CONFIG_ASSET);

    let meta_bytes = extract_entry_bytes(&mut file, &meta_entry)?;
    let parsed = parse_il2cpp_metadata_literals(&meta_bytes)?;

    let mut dex_storage: Vec<Vec<u8>> = Vec::new();
    for entry in entries.iter().filter(|e| e.name.ends_with(".dex")) {
        if let Ok(bytes) = extract_entry_bytes(&mut file, entry) {
            dex_storage.push(bytes);
        }
    }
    let dex_refs: Vec<&[u8]> = dex_storage.iter().map(Vec::as_slice).collect();
    let has_unity_bridge_dex_hook = dex_has_unity_bridge_hooks(&dex_refs);
    let has_private_billing_overlay = dex_has_private_billing_overlay(&dex_refs);

    let manifest_bytes = entries
        .iter()
        .find(|e| e.name == "AndroidManifest.xml")
        .and_then(|e| extract_entry_bytes(&mut file, e).ok());
    let arsc_bytes = entries
        .iter()
        .find(|e| e.name == "resources.arsc")
        .and_then(|e| extract_entry_bytes(&mut file, e).ok());
    let security_audit = audit_apk_telemetry(
        &dex_refs,
        manifest_bytes.as_deref(),
        arsc_bytes.as_deref(),
    );

    // Inspect ABI layout, Firebase C++ libs, and ELF PT_LOAD alignment of every arm64-v8a .so.
    let mut abi_set: BTreeSet<String> = BTreeSet::new();
    let mut armeabi_v7a_lib_count = 0usize;
    let mut firebase_cpp_libs: Vec<String> = Vec::new();
    let mut arm64_lib_count = 0usize;
    let mut non_16kb_arm64_libs: Vec<NativeLibAlignmentInfo> = Vec::new();
    let mut libpenguin_alignment: Option<u64> = None;

    for entry in &entries {
        if let Some(rest) = entry.name.strip_prefix("lib/")
            && let Some((abi, file_name)) = rest.split_once('/')
            && file_name.ends_with(".so")
        {
            abi_set.insert(abi.to_string());
            if abi == "armeabi-v7a" {
                armeabi_v7a_lib_count += 1;
            } else if abi == "arm64-v8a" {
                arm64_lib_count += 1;
                if file_name.starts_with("libFirebaseCpp")
                    || file_name == "libMaxVertexUniformUtility.so"
                {
                    firebase_cpp_libs.push(entry.name.clone());
                }
                if let Ok(prefix) = extract_entry_prefix(&mut file, entry, 16 * 1024)
                    && let Some(min_align) = parse_elf64_min_pt_load_align(&prefix)
                {
                    if entry.name == ARM64_PENGUIN_SO_ENTRY {
                        libpenguin_alignment = Some(min_align);
                    }
                    if min_align < ANDROID_15_MIN_PAGE_ALIGN {
                        non_16kb_arm64_libs.push(NativeLibAlignmentInfo {
                            entry_name: entry.name.clone(),
                            min_pt_load_align: min_align,
                            size_bytes: entry.uncomp_size,
                        });
                    }
                }
            }
        }
    }
    firebase_cpp_libs.sort();
    non_16kb_arm64_libs.sort_by(|a, b| a.entry_name.cmp(&b.entry_name));

    let libil2cpp_sha256 = entries
        .iter()
        .find(|e| e.name == ARM64_IL2CPP_SO_ENTRY)
        .and_then(|e| hash_entry_sha256_streaming(&mut file, e).ok());
    let libunity_sha256 = entries
        .iter()
        .find(|e| e.name == ARM64_UNITY_SO_ENTRY)
        .and_then(|e| hash_entry_sha256_streaming(&mut file, e).ok());

    let effective_ws = workspace_root
        .map(Path::to_path_buf)
        .or_else(|| apk_path.parent().and_then(|p| p.parent()).map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let deltas = load_stock_delta_manifests(&effective_ws);

    let mut matched_stock_delta: Option<(PathBuf, StockDeltaManifest)> = None;
    let mut matches_patched_hashes = false;

    for (path, manifest) in deltas {
        let all_match_source = manifest.files.iter().all(|f| match f.entry_name.as_str() {
            ARM64_IL2CPP_SO_ENTRY => libil2cpp_sha256
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(&f.source_sha256)),
            ARM64_UNITY_SO_ENTRY => libunity_sha256
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(&f.source_sha256)),
            _ => false,
        });
        if all_match_source {
            matched_stock_delta = Some((path, manifest));
            break;
        }
        let all_match_target = manifest.files.iter().all(|f| match f.entry_name.as_str() {
            ARM64_IL2CPP_SO_ENTRY => libil2cpp_sha256
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(&f.target_sha256)),
            ARM64_UNITY_SO_ENTRY => libunity_sha256
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(&f.target_sha256)),
            _ => false,
        });
        if all_match_target {
            matches_patched_hashes = true;
        }
    }

    let is_official_url = parsed.current_server_url.contains("llas.bushimo.jp");
    let base_kind = if has_embedded_server_zip {
        ApkBaseKind::PrePatchedEmbedded
    } else if matched_stock_delta.is_some()
        || (is_official_url
            && !has_unity_bridge_dex_hook
            && !has_libmain_trampoline
            && !has_embedded_server_lib)
    {
        ApkBaseKind::StockOfficial
    } else if matches_patched_hashes
        || has_unity_bridge_dex_hook
        || has_libmain_trampoline
        || has_rust_bridge_config
        || !is_official_url
    {
        ApkBaseKind::PrePatchedExternal
    } else {
        ApkBaseKind::UnknownCustom
    };

    let eos_crash_patch_status = if matches_patched_hashes {
        "already_patched".to_string()
    } else if matched_stock_delta.is_some() {
        "stock_delta_ready".to_string()
    } else if base_kind == ApkBaseKind::StockOfficial {
        "stock_delta_missing".to_string()
    } else if matches!(
        base_kind,
        ApkBaseKind::PrePatchedEmbedded | ApkBaseKind::PrePatchedExternal
    ) {
        "already_patched".to_string()
    } else {
        "unknown".to_string()
    };

    let (matched_stock_delta_id, matched_stock_delta_path, matched_stock_delta_summary) =
        if let Some((path, manifest)) = &matched_stock_delta {
            let summary = manifest
                .files
                .iter()
                .map(|f| {
                    let short = f.entry_name.rsplit('/').next().unwrap_or(&f.entry_name);
                    format!("{} ({} bytes)", short, f.total_patched_bytes())
                })
                .collect::<Vec<_>>()
                .join(" + ");
            (Some(manifest.id.clone()), Some(path.clone()), Some(summary))
        } else {
            (None, None, None)
        };

    let current_rsa_sha1 = parsed
        .current_rsa_xml
        .as_ref()
        .map(|xml| hex::encode(Sha1::digest(xml.as_bytes())));

    let server_rsa_matches = match (server_public_key_pem, parsed.current_rsa_xml.as_deref()) {
        (Some(pem_path), Some(apk_xml)) => RsaKeys::public_key_xml_from_pem(pem_path)
            .ok()
            .map(|srv_xml| srv_xml == apk_xml),
        _ => None,
    };

    let recommended_bridge_mode = if has_unity_bridge_dex_hook {
        "unity_dex_hook".to_string()
    } else {
        "libmain_trampoline".to_string()
    };

    let mut action_plan: Vec<ApkActionPlanItem> = Vec::new();
    // 1. Metadata endpoint & RSA
    if is_official_url || server_rsa_matches == Some(false) {
        action_plan.push(ApkActionPlanItem {
            severity: "required".into(),
            code: "metadata_url_rsa".into(),
            title: "Replace API endpoint and RSA key in global-metadata.dat".into(),
            detail: format!(
                "Current URL is {} and RSA match is {:?}. Patcher will update global-metadata.dat to trust your server.",
                parsed.current_server_url, server_rsa_matches
            ),
        });
    } else {
        action_plan.push(ApkActionPlanItem {
            severity: "ok".into(),
            code: "metadata_url_rsa".into(),
            title: "API endpoint and RSA key ready".into(),
            detail: format!(
                "Endpoint currently points to {} (will update to target URL/bridge).",
                parsed.current_server_url
            ),
        });
    }

    // 2. EOS screen & Unity frequent crash binary patches
    match eos_crash_patch_status.as_str() {
        "stock_delta_ready" => {
            action_plan.push(ApkActionPlanItem {
                severity: "required".into(),
                code: "stock_eos_crash_delta".into(),
                title: "Apply verified Stock 3.12.0 EOS screen & Unity crash delta".into(),
                detail: format!(
                    "Matched SHA-256 delta '{}': {}. Preserves 64 KB-aligned stock libPenguin.so.",
                    matched_stock_delta_id.as_deref().unwrap_or(""),
                    matched_stock_delta_summary.as_deref().unwrap_or("")
                ),
            });
        }
        "stock_delta_missing" => {
            action_plan.push(ApkActionPlanItem {
                severity: "warning".into(),
                code: "stock_eos_crash_delta".into(),
                title: "No stock 3.12.0 EOS/crash delta found in android/stock_patches/".into(),
                detail: "Unpatched 3.12.0 libil2cpp.so shows the End-of-Service screen unless a matching SHA-256 delta manifest is placed under android/stock_patches/.".into(),
            });
        }
        _ => {
            action_plan.push(ApkActionPlanItem {
                severity: "ok".into(),
                code: "stock_eos_crash_delta".into(),
                title: "EOS screen & Unity crash fixes already present".into(),
                detail: "Binary hashes match patched 3.12.0 client libraries.".into(),
            });
        }
    }

    // 3. Bridge loading strategy
    if has_unity_bridge_dex_hook {
        action_plan.push(ApkActionPlanItem {
            severity: if has_embedded_server_zip {
                "recommended".into()
            } else {
                "ok".into()
            },
            code: "bridge_loader".into(),
            title: "UnityPlayer DEX bridge hook detected".into(),
            detail: "Can swap in 16 KB-aligned Rust libIdolFestive.so + libUnpackIdolFestive.so directly (with LAN Host Seeker & /_bridge/ switcher).".into(),
        });
    } else {
        let shim_ok = detect_rust_main_shim(&effective_ws).is_some();
        action_plan.push(ApkActionPlanItem {
            severity: if shim_ok { "recommended".into() } else { "warning".into() },
            code: "bridge_loader".into(),
            title: if has_libmain_trampoline {
                "libmain.so Rust bridge trampoline already installed".into()
            } else {
                "Stock DEX (no UnityPlayer hook): use clean-room libmain.so trampoline".into()
            },
            detail: if shim_ok {
                "Patcher will move stock libmain.so -> libmain_orig.so and drop in our 16 KB-aligned Rust libmain.so + libIdolFestive.so (zero classes.dex/Manifest changes needed).".into()
            } else {
                "Build android/arm64-v8a/libmain.so first to inject Rust Bridge into a stock APK, or disable Rust Bridge for direct URL mode.".into()
            },
        });
    }

    // 4. Legacy embedded zip cleanup
    if has_embedded_server_zip {
        action_plan.push(ApkActionPlanItem {
            severity: "recommended".into(),
            code: "strip_embedded_zip".into(),
            title: "Strip legacy assets/idolfestive.zip (~348 MiB)".into(),
            detail: "Removes the old Go embedded server bundle so the APK stays slim and avoids Android 13+ unpack errors.".into(),
        });
    }

    // 5. Stock 32-bit + Firebase C++ cleanup & Android 15 16 KB alignment check
    if armeabi_v7a_lib_count > 0 || !firebase_cpp_libs.is_empty() {
        action_plan.push(ApkActionPlanItem {
            severity: "recommended".into(),
            code: "strip_stock_bloat".into(),
            title: format!(
                "Strip {} 32-bit armeabi-v7a libs + {} 4 KB Firebase/MaxVertex libs",
                armeabi_v7a_lib_count,
                firebase_cpp_libs.len()
            ),
            detail: "Makes the output APK ARM64-only and removes all 0x1000 (4 KB) stock Firebase C++ libraries for Android 15 16 KB page-size compatibility.".into(),
        });
    }
    if let Some(peng_align) = libpenguin_alignment {
        if peng_align < ANDROID_15_MIN_PAGE_ALIGN {
            action_plan.push(ApkActionPlanItem {
                severity: "warning".into(),
                code: "libpenguin_alignment".into(),
                title: format!(
                    "libPenguin.so is 4 KB aligned ({:#x}) in this base APK",
                    peng_align
                ),
                detail: "Android 15 16 KB-page devices reject 0x1000-aligned .so files. Patching from the clean stock 3.12.0 APK keeps stock's 64 KB (0x10000) libPenguin.so.".into(),
            });
        } else {
            action_plan.push(ApkActionPlanItem {
                severity: "ok".into(),
                code: "libpenguin_alignment".into(),
                title: format!("libPenguin.so is 16 KB+ aligned ({:#x})", peng_align),
                detail: "Stock 64 KB alignment preserved; Android 15 16 KB page-size compatible.".into(),
            });
        }
    }

    // 6. Telemetry check
    if security_audit.third_party_telemetry_count > 0 {
        action_plan.push(ApkActionPlanItem {
            severity: "recommended".into(),
            code: "dex_telemetry".into(),
            title: format!(
                "Redirect {} third-party DEX telemetry URLs locally",
                security_audit.third_party_telemetry_count
            ),
            detail: "Keeps Firebase, Crashlytics, SmartBeat, and Adjust traffic offline inside your private server.".into(),
        });
    } else {
        action_plan.push(ApkActionPlanItem {
            severity: "ok".into(),
            code: "dex_telemetry".into(),
            title: "DEX telemetry already redirected locally".into(),
            detail: format!(
                "{} telemetry endpoints already point to local server.",
                security_audit.redirected_telemetry_count
            ),
        });
    }

    // 7. Private Exchange billing overlay check
    if has_private_billing_overlay {
        action_plan.push(ApkActionPlanItem {
            severity: "ok".into(),
            code: "private_billing_overlay".into(),
            title: "IdolFestive Private Exchange billing overlay installed".into(),
            detail: "Clean-room Material 3 in-game currency checkout overlay (classes2.dex) is already bundled.".into(),
        });
    } else if detect_billing_overlay_dex(&effective_ws).is_some() {
        action_plan.push(ApkActionPlanItem {
            severity: "recommended".into(),
            code: "private_billing_overlay".into(),
            title: "Inject IdolFestive Private Exchange billing overlay (classes2.dex)".into(),
            detail: "Replaces defunct Google Play Billing with the adaptive Material 3 in-game currency overlay for All Stars Pass, Special Deals, and Star Gems.".into(),
        });
    } else {
        action_plan.push(ApkActionPlanItem {
            severity: "warning".into(),
            code: "private_billing_overlay".into(),
            title: "Private Exchange overlay classes2.dex not built yet".into(),
            detail: "Build android/billing-overlay/classes2.dex via python3 scripts/idolfestive_build.py billing-dex to enable in-game currency Shop & All Stars Pass purchases.".into(),
        });
    }

    let all_arm64_libs_16kb_ready = non_16kb_arm64_libs.is_empty();
    let structure = ApkStructureReport {
        base_kind,
        base_kind_label: base_kind.label().to_string(),
        abis: abi_set.into_iter().collect(),
        has_armeabi_v7a: armeabi_v7a_lib_count > 0,
        armeabi_v7a_lib_count,
        firebase_cpp_libs,
        has_unity_bridge_dex_hook,
        has_libmain_trampoline,
        has_rust_bridge_config,
        has_private_billing_overlay,
        libil2cpp_sha256,
        libunity_sha256,
        libpenguin_alignment,
        arm64_lib_count,
        non_16kb_arm64_libs,
        all_arm64_libs_16kb_ready,
        eos_crash_patch_status,
        matched_stock_delta_id,
        matched_stock_delta_path,
        matched_stock_delta_summary,
        recommended_bridge_mode,
        action_plan,
    };

    Ok(ApkInspectionReport {
        apk_path: apk_path.to_path_buf(),
        apk_size_bytes,
        entry_count: entries.len(),
        metadata_version: parsed.version,
        detected_region: parsed.detected_region,
        startup_key: parsed.startup_key,
        current_server_url: parsed.current_server_url,
        url_literal_index: parsed.url_literal_index,
        current_rsa_xml: parsed.current_rsa_xml,
        rsa_literal_index: parsed.rsa_literal_index,
        current_rsa_sha1,
        server_rsa_matches,
        has_embedded_server_zip,
        has_embedded_server_lib,
        structure,
        security_audit,
        tools: HostSigningTools::detect(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZipAlignmentReport {
    pub aligned_4b_ok: bool,
    pub aligned_16kb_so_ok: bool,
    pub stored_entries_checked: usize,
    pub stored_so_checked: usize,
    pub misaligned_entries: Vec<String>,
}

/// Verifies that every uncompressed (`STORED`) entry in an APK is aligned to 4 bytes,
/// and every uncompressed native shared library (`lib/*.so`) is aligned to 16 KiB (16,384 bytes).
pub fn verify_apk_zip_alignment(apk_path: &Path) -> Result<ZipAlignmentReport> {
    let mut file =
        File::open(apk_path).with_context(|| format!("failed to open {}", apk_path.display()))?;
    let entries = read_zip_central_directory(&mut file)?;
    let mut aligned_4b_ok = true;
    let mut aligned_16kb_so_ok = true;
    let mut stored_entries_checked = 0usize;
    let mut stored_so_checked = 0usize;
    let mut misaligned_entries = Vec::new();

    for entry in &entries {
        if entry.method != 0 {
            continue;
        }
        stored_entries_checked += 1;
        let data_off = entry_data_offset(&mut file, entry)?;
        let is_so = is_native_so_entry(&entry.name);
        if is_so {
            stored_so_checked += 1;
            if data_off % 16_384 != 0 {
                aligned_16kb_so_ok = false;
                misaligned_entries.push(format!(
                    "{} (offset {}, expected 16384-byte alignment)",
                    entry.name, data_off
                ));
            }
        } else if data_off % 4 != 0 {
            aligned_4b_ok = false;
            misaligned_entries.push(format!(
                "{} (offset {}, expected 4-byte alignment)",
                entry.name, data_off
            ));
        }
    }

    Ok(ZipAlignmentReport {
        aligned_4b_ok,
        aligned_16kb_so_ok,
        stored_entries_checked,
        stored_so_checked,
        misaligned_entries,
    })
}

fn is_native_so_entry(entry_name: &str) -> bool {
    entry_name.starts_with("lib/") && entry_name.ends_with(".so")
}

fn should_store_uncompressed(entry_name: &str) -> bool {
    is_native_so_entry(entry_name)
}

fn required_stored_alignment(entry_name: &str, method: u16) -> u64 {
    if method != 0 {
        return 1;
    }
    if is_native_so_entry(entry_name) {
        16 * 1024
    } else {
        4
    }
}

fn compute_zip_extra_padding(written_offset: u64, name_len: usize, align_bytes: u64) -> usize {
    if align_bytes <= 1 {
        return 0;
    }
    let unpadded_data_offset = written_offset + 30 + name_len as u64;
    let rem = unpadded_data_offset % align_bytes;
    if rem == 0 {
        0
    } else {
        (align_bytes - rem) as usize
    }
}

fn repack_apk_streaming(
    src_path: &Path,
    dst_path: &Path,
    replacements: &std::collections::HashMap<String, Vec<u8>>,
    strip_embedded_zip: bool,
    strip_stock_incompatible_libs: bool,
) -> Result<usize> {
    let mut src = File::open(src_path)?;
    let entries = read_zip_central_directory(&mut src)?;

    // (method, crc32, uncomp_size, payload_bytes)
    let mut prepared: std::collections::HashMap<&str, (u16, u32, u32, Vec<u8>)> =
        std::collections::HashMap::with_capacity(replacements.len());
    for (name, plain) in replacements {
        let crc = crc32fast::hash(plain);
        if should_store_uncompressed(name) {
            prepared.insert(name.as_str(), (0u16, crc, plain.len() as u32, plain.clone()));
        } else {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(plain)?;
            let comp = enc.finish()?;
            prepared.insert(name.as_str(), (8u16, crc, plain.len() as u32, comp));
        }
    }

    if let Some(parent) = dst_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let out_file = File::create(dst_path)
        .with_context(|| format!("failed to create {}", dst_path.display()))?;
    let mut writer = BufWriter::with_capacity(256 * 1024, out_file);
    let mut written_offset = 0u64;
    let mut new_cd: Vec<ZipCdEntry> = Vec::with_capacity(entries.len() + replacements.len());
    let mut written_replacements: std::collections::HashSet<&str> =
        std::collections::HashSet::with_capacity(replacements.len());
    let mut stripped_stock_libs_count = 0usize;

    for entry in &entries {
        if is_apk_signature_entry(&entry.name) {
            continue;
        }
        if strip_embedded_zip
            && (entry.name == EMBEDDED_SERVER_ARCHIVE || entry.name == EMBEDDED_SERVER_VERSION)
        {
            continue;
        }
        if strip_stock_incompatible_libs && is_stock_incompatible_lib_entry(&entry.name) {
            stripped_stock_libs_count += 1;
            continue;
        }

        let name_bytes = entry.name.as_bytes();
        // Clear bit 3 (data descriptor) because exact CRC32 and sizes are written in the LFH.
        let clean_flags = entry.flags & !0x0008;
        let replaced = prepared.get(entry.name.as_str());

        let (method, crc32, comp_size, uncomp_size) =
            if let Some((m, crc, uncomp, payload)) = replaced {
                written_replacements.insert(entry.name.as_str());
                (*m, *crc, payload.len() as u32, *uncomp)
            } else {
                (
                    entry.method,
                    entry.crc32,
                    entry.comp_size,
                    entry.uncomp_size,
                )
            };

        let local_offset = written_offset as u32;
        let align_bytes = required_stored_alignment(&entry.name, method);
        let pad_len = compute_zip_extra_padding(written_offset, name_bytes.len(), align_bytes);

        let mut lfh = [0u8; 30];
        write_u32_le(&mut lfh, 0, ZIP_LFH_SIG);
        write_u16_le(&mut lfh, 4, entry.version_needed.max(20));
        write_u16_le(&mut lfh, 6, clean_flags);
        write_u16_le(&mut lfh, 8, method);
        write_u16_le(&mut lfh, 10, entry.mod_time);
        write_u16_le(&mut lfh, 12, entry.mod_date);
        write_u32_le(&mut lfh, 14, crc32);
        write_u32_le(&mut lfh, 18, comp_size);
        write_u32_le(&mut lfh, 22, uncomp_size);
        write_u16_le(&mut lfh, 26, name_bytes.len() as u16);
        write_u16_le(&mut lfh, 28, pad_len as u16);

        writer.write_all(&lfh)?;
        writer.write_all(name_bytes)?;
        if pad_len > 0 {
            let zeros = vec![0u8; pad_len];
            writer.write_all(&zeros)?;
        }
        written_offset += 30 + name_bytes.len() as u64 + pad_len as u64;

        if let Some((_, _, _, payload)) = replaced {
            writer.write_all(payload)?;
            written_offset += payload.len() as u64;
        } else {
            let src_data_off = entry_data_offset(&mut src, entry)?;
            src.seek(SeekFrom::Start(src_data_off))?;
            let mut limited = BufReader::with_capacity(256 * 1024, (&mut src).take(comp_size as u64));
            let copied = std::io::copy(&mut limited, &mut writer)?;
            if copied != comp_size as u64 {
                bail!("short copy for ZIP entry '{}'", entry.name);
            }
            written_offset += copied;
        }

        new_cd.push(ZipCdEntry {
            name: entry.name.clone(),
            version_made_by: entry.version_made_by,
            version_needed: entry.version_needed.max(20),
            flags: clean_flags,
            method,
            mod_time: entry.mod_time,
            mod_date: entry.mod_date,
            crc32,
            comp_size,
            uncomp_size,
            int_attr: entry.int_attr,
            ext_attr: entry.ext_attr,
            local_header_offset: local_offset,
        });
    }

    // Append any newly added entries (such as assets/idolfestive_bridge.json or injected .so libs).
    let mut added_names: Vec<&str> = prepared
        .keys()
        .copied()
        .filter(|name| !written_replacements.contains(name))
        .collect();
    added_names.sort_unstable();
    for name in added_names {
        let (method, crc32, uncomp_size, payload) = &prepared[name];
        let comp_size = payload.len() as u32;
        let name_bytes = name.as_bytes();
        let local_offset = written_offset as u32;
        let align_bytes = required_stored_alignment(name, *method);
        let pad_len = compute_zip_extra_padding(written_offset, name_bytes.len(), align_bytes);

        let mut lfh = [0u8; 30];
        write_u32_le(&mut lfh, 0, ZIP_LFH_SIG);
        write_u16_le(&mut lfh, 4, 20);
        write_u16_le(&mut lfh, 6, 0);
        write_u16_le(&mut lfh, 8, *method);
        write_u16_le(&mut lfh, 10, 0);
        write_u16_le(&mut lfh, 12, 0);
        write_u32_le(&mut lfh, 14, *crc32);
        write_u32_le(&mut lfh, 18, comp_size);
        write_u32_le(&mut lfh, 22, *uncomp_size);
        write_u16_le(&mut lfh, 26, name_bytes.len() as u16);
        write_u16_le(&mut lfh, 28, pad_len as u16);

        writer.write_all(&lfh)?;
        writer.write_all(name_bytes)?;
        if pad_len > 0 {
            let zeros = vec![0u8; pad_len];
            writer.write_all(&zeros)?;
        }
        writer.write_all(payload)?;
        written_offset += 30 + name_bytes.len() as u64 + pad_len as u64 + payload.len() as u64;

        new_cd.push(ZipCdEntry {
            name: name.to_string(),
            version_made_by: 20,
            version_needed: 20,
            flags: 0,
            method: *method,
            mod_time: 0,
            mod_date: 0,
            crc32: *crc32,
            comp_size,
            uncomp_size: *uncomp_size,
            int_attr: 0,
            ext_attr: 0,
            local_header_offset: local_offset,
        });
    }

    let cd_start = written_offset;
    for entry in &new_cd {
        let name_bytes = entry.name.as_bytes();
        let mut cdh = [0u8; 46];
        write_u32_le(&mut cdh, 0, ZIP_CDH_SIG);
        write_u16_le(&mut cdh, 4, entry.version_made_by);
        write_u16_le(&mut cdh, 6, entry.version_needed);
        write_u16_le(&mut cdh, 8, entry.flags);
        write_u16_le(&mut cdh, 10, entry.method);
        write_u16_le(&mut cdh, 12, entry.mod_time);
        write_u16_le(&mut cdh, 14, entry.mod_date);
        write_u32_le(&mut cdh, 16, entry.crc32);
        write_u32_le(&mut cdh, 20, entry.comp_size);
        write_u32_le(&mut cdh, 24, entry.uncomp_size);
        write_u16_le(&mut cdh, 28, name_bytes.len() as u16);
        write_u16_le(&mut cdh, 30, 0);
        write_u16_le(&mut cdh, 32, 0);
        write_u16_le(&mut cdh, 34, 0);
        write_u16_le(&mut cdh, 36, entry.int_attr);
        write_u32_le(&mut cdh, 38, entry.ext_attr);
        write_u32_le(&mut cdh, 42, entry.local_header_offset);
        writer.write_all(&cdh)?;
        writer.write_all(name_bytes)?;
        written_offset += 46 + name_bytes.len() as u64;
    }

    let cd_size = (written_offset - cd_start) as u32;
    let count = new_cd.len() as u16;
    let mut eocd = [0u8; 22];
    write_u32_le(&mut eocd, 0, ZIP_EOCD_SIG);
    write_u16_le(&mut eocd, 4, 0);
    write_u16_le(&mut eocd, 6, 0);
    write_u16_le(&mut eocd, 8, count);
    write_u16_le(&mut eocd, 10, count);
    write_u32_le(&mut eocd, 12, cd_size);
    write_u32_le(&mut eocd, 16, cd_start as u32);
    write_u16_le(&mut eocd, 20, 0);
    writer.write_all(&eocd)?;
    writer.flush()?;
    Ok(stripped_stock_libs_count)
}

fn ensure_signing_keystore(workspace_root: &Path, keytool: &Path) -> Result<PathBuf> {
    let ks_path = workspace_root.join("idolfestive_apk.keystore");
    if ks_path.exists() {
        return Ok(ks_path);
    }
    let output = Command::new(keytool)
        .args([
            "-genkeypair",
            "-v",
            "-keystore",
            ks_path.to_str().context("non-UTF8 keystore path")?,
            "-storetype",
            "PKCS12",
            "-alias",
            "idolfestive",
            "-keyalg",
            "RSA",
            "-keysize",
            "2048",
            "-validity",
            "10000",
            "-storepass",
            "idolfestive",
            "-keypass",
            "idolfestive",
            "-dname",
            "CN=IdolFestive, OU=SIFAS, O=Local, C=JP",
        ])
        .output()
        .context("failed to run keytool")?;
    if !output.status.success() {
        bail!(
            "keytool failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(ks_path)
}

/// Patches a SIFAS APK and emits a pure-Rust 4-byte / 16-KiB ZIP-aligned APK without
/// invoking external host signing tools (`zipalign`, `apksigner`, `keytool`).
///
/// Designed for Android on-device patching where Google's `apksig` library signs the
/// resulting aligned APK in-process on ART.
pub fn patch_apk_unsigned_aligned(req: &ApkPatchRequest) -> Result<ApkPatchReport> {
    patch_apk_inner(req, false)
}

pub fn patch_apk(req: &ApkPatchRequest) -> Result<ApkPatchReport> {
    patch_apk_inner(req, true)
}

fn patch_apk_inner(req: &ApkPatchRequest, run_external_signer: bool) -> Result<ApkPatchReport> {
    let started = Instant::now();
    let inspection = inspect_apk_with_workspace(
        &req.source_apk,
        req.server_public_key_pem.as_deref(),
        Some(&req.workspace_root),
    )?;

    let new_rsa_xml = if req.replace_rsa_key {
        if let Some(pem) = req.server_public_key_pem.as_deref() {
            Some(RsaKeys::public_key_xml_from_pem(pem)?)
        } else {
            None
        }
    } else {
        None
    };

    let mut src_file = File::open(&req.source_apk)?;
    let entries = read_zip_central_directory(&mut src_file)?;
    let meta_entry = entries
        .iter()
        .find(|e| e.name == IL2CPP_METADATA_ENTRY)
        .context("missing global-metadata.dat")?
        .clone();
    let orig_meta = extract_entry_bytes(&mut src_file, &meta_entry)?;

    let effective_metadata_url = if req.inject_rust_bridge {
        DEFAULT_BRIDGE_LISTEN_URL.to_string()
    } else {
        req.new_server_url.trim().trim_end_matches('/').to_string()
    };

    let (patched_meta, rsa_key_updated, relocated_string_table) =
        patch_il2cpp_metadata(&orig_meta, &effective_metadata_url, new_rsa_xml.as_deref())?;

    let mut replacements: std::collections::HashMap<String, Vec<u8>> =
        std::collections::HashMap::new();
    replacements.insert(IL2CPP_METADATA_ENTRY.to_string(), patched_meta);

    // Apply SHA-256-verified stock 3.12.0 EOS screen + Unity frequent-crash delta if requested & matched.
    let mut applied_stock_delta_id: Option<String> = None;
    if req.apply_stock_delta
        && let Some(delta_path) = inspection.structure.matched_stock_delta_path.as_ref()
    {
        let raw_manifest = fs::read_to_string(delta_path).with_context(|| {
            format!("failed reading stock delta manifest {}", delta_path.display())
        })?;
        let manifest: StockDeltaManifest = serde_json::from_str(&raw_manifest).with_context(|| {
            format!("invalid stock delta manifest {}", delta_path.display())
        })?;
        for file_delta in &manifest.files {
            let entry = entries
                .iter()
                .find(|e| e.name == file_delta.entry_name)
                .with_context(|| {
                    format!(
                        "APK missing entry '{}' required by delta '{}'",
                        file_delta.entry_name, manifest.id
                    )
                })?
                .clone();
            let orig_bytes = extract_entry_bytes(&mut src_file, &entry)?;
            let patched_bytes = apply_file_delta(&orig_bytes, file_delta)?;
            replacements.insert(file_delta.entry_name.clone(), patched_bytes);
        }
        applied_stock_delta_id = Some(manifest.id);
    }

    let mut injected_rust_bridge = false;
    let mut bridge_injection_mode = "none".to_string();
    let strip_embedded = req.strip_embedded_server_zip || req.inject_rust_bridge;
    if req.inject_rust_bridge {
        let (detected_bridge, detected_unpack) = detect_rust_bridge_artifacts(&req.workspace_root);
        let bridge_so = req
            .bridge_lib_so
            .clone()
            .or(detected_bridge)
            .context("Rust bridge libIdolFestive.so (arm64-v8a) not found; build android/arm64-v8a/libIdolFestive.so first")?;
        let bridge_bytes = fs::read(&bridge_so)
            .with_context(|| format!("failed reading {}", bridge_so.display()))?;
        let bridge_json = req
            .bridge_config_json
            .clone()
            .unwrap_or_else(|| build_bridge_config_json(&req.new_server_url));

        replacements.insert(ARM64_IDOLFESTIVE_SO_ENTRY.to_string(), bridge_bytes);
        replacements.insert(BRIDGE_CONFIG_ASSET.to_string(), bridge_json.into_bytes());

        if inspection.structure.has_unity_bridge_dex_hook {
            // Pre-patched APK path: UnityPlayer already invokes unpackIdolFestive + loads libIdolFestive.so.
            let unpack_so = req
                .unpack_lib_so
                .clone()
                .or(detected_unpack)
                .context("Rust unpack stub libUnpackIdolFestive.so (arm64-v8a) not found; build android/arm64-v8a/libUnpackIdolFestive.so first")?;
            let unpack_bytes = fs::read(&unpack_so)
                .with_context(|| format!("failed reading {}", unpack_so.display()))?;
            replacements.insert(ARM64_UNPACK_SO_ENTRY.to_string(), unpack_bytes);
            bridge_injection_mode = "unity_dex_hook".to_string();
        } else {
            // Clean Stock APK path: zero DEX/Manifest changes! Rename stock libmain.so -> libmain_orig.so
            // and install our 16 KB-aligned Rust libmain.so trampoline that boots libIdolFestive.so then forwards to libmain_orig.so.
            let main_shim_so = req
                .main_shim_so
                .clone()
                .or_else(|| detect_rust_main_shim(&req.workspace_root))
                .context("Rust libmain.so trampoline (android/arm64-v8a/libmain.so) not found; build idolfestive-main-shim for aarch64-linux-android first")?;
            let main_shim_bytes = fs::read(&main_shim_so)
                .with_context(|| format!("failed reading {}", main_shim_so.display()))?;

            if !inspection.structure.has_libmain_trampoline {
                let orig_main_entry = entries
                    .iter()
                    .find(|e| e.name == ARM64_MAIN_SO_ENTRY)
                    .context("APK missing lib/arm64-v8a/libmain.so required for stock bridge trampoline")?
                    .clone();
                let orig_main_bytes = extract_entry_bytes(&mut src_file, &orig_main_entry)?;
                replacements.insert(ARM64_MAIN_ORIG_SO_ENTRY.to_string(), orig_main_bytes);
            }
            replacements.insert(ARM64_MAIN_SO_ENTRY.to_string(), main_shim_bytes);
            bridge_injection_mode = "libmain_trampoline".to_string();
        }
        injected_rust_bridge = true;
    }

    let mut redirected_telemetry_urls = 0usize;
    if req.redirect_telemetry_to_server {
        for dex_entry in entries.iter().filter(|e| e.name.ends_with(".dex")) {
            let orig_dex = extract_entry_bytes(&mut src_file, dex_entry)?;
            let (patched_dex, summary) = patch_dex_telemetry(&orig_dex, &effective_metadata_url)?;
            if summary.redirected_urls > 0 {
                redirected_telemetry_urls += summary.redirected_urls;
                replacements.insert(dex_entry.name.clone(), patched_dex);
            }
        }
    }

    let mut injected_billing_overlay = false;
    if req.inject_billing_overlay {
        if !req.inject_rust_bridge {
            bail!(
                "Private Exchange billing overlay requires the Rust bridge interceptor (libIdolFestive.so) to be enabled"
            );
        }
        let overlay_dex_path = req
            .billing_overlay_dex
            .clone()
            .or_else(|| detect_billing_overlay_dex(&req.workspace_root))
            .context("Private Exchange billing overlay DEX not found; run python3 scripts/idolfestive_build.py billing-dex first")?;
        let overlay_dex_bytes = fs::read(&overlay_dex_path)
            .with_context(|| format!("failed reading {}", overlay_dex_path.display()))?;
        if !dex_has_private_billing_overlay(&[overlay_dex_bytes.as_slice()]) {
            bail!(
                "{} does not contain com.idolfestive.billing.PrivateExchangeDialog",
                overlay_dex_path.display()
            );
        }

        let mut existing_overlay_entry: Option<String> = None;
        let mut existing_dex_names: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        for dex_entry in entries.iter().filter(|e| e.name.ends_with(".dex")) {
            existing_dex_names.insert(dex_entry.name.clone());
            let current_dex = if let Some(already_modified) = replacements.get(&dex_entry.name) {
                already_modified.clone()
            } else {
                extract_entry_bytes(&mut src_file, dex_entry)?
            };
            if dex_has_private_billing_overlay(&[current_dex.as_slice()]) {
                existing_overlay_entry = Some(dex_entry.name.clone());
                continue;
            }
            let (renamed_dex, did_rename) = rename_dex_unity_bridge_class(&current_dex)?;
            if did_rename {
                replacements.insert(dex_entry.name.clone(), renamed_dex);
            }
        }

        let target_dex_name = existing_overlay_entry.unwrap_or_else(|| {
            let mut idx = 2usize;
            loop {
                let candidate = format!("classes{}.dex", idx);
                if !existing_dex_names.contains(&candidate) {
                    break candidate;
                }
                idx += 1;
            }
        });
        replacements.insert(target_dex_name, overlay_dex_bytes);
        injected_billing_overlay = true;
    }
    drop(src_file);

    let aligned_tmp = req.output_apk.with_extension("aligned.tmp.apk");

    let stripped_stock_libs_count = repack_apk_streaming(
        &req.source_apk,
        &aligned_tmp,
        &replacements,
        strip_embedded,
        req.strip_stock_incompatible_libs,
    )?;
    let align_report = verify_apk_zip_alignment(&aligned_tmp)?;
    let aligned = align_report.aligned_4b_ok && align_report.aligned_16kb_so_ok;

    let (signed, verified) = if run_external_signer {
        let tools = HostSigningTools::detect();
        if let (Some(apksigner), Some(keytool)) = (&tools.apksigner, &tools.keytool) {
            let ks_path = ensure_signing_keystore(&req.workspace_root, keytool)?;
            let sign_out = Command::new(apksigner)
                .arg("sign")
                .arg("--ks")
                .arg(&ks_path)
                .args(["--ks-pass", "pass:idolfestive", "--key-pass", "pass:idolfestive"])
                .arg("--out")
                .arg(&req.output_apk)
                .arg(&aligned_tmp)
                .output()
                .context("failed to execute apksigner sign")?;
            let _ = fs::remove_file(&aligned_tmp);
            if !sign_out.status.success() {
                bail!(
                    "apksigner sign failed: {}",
                    String::from_utf8_lossy(&sign_out.stderr)
                );
            }

            let verify_out = Command::new(apksigner)
                .arg("verify")
                .arg(&req.output_apk)
                .output()
                .context("failed to execute apksigner verify")?;
            (true, verify_out.status.success())
        } else {
            fs::rename(&aligned_tmp, &req.output_apk)?;
            (false, false)
        }
    } else {
        fs::rename(&aligned_tmp, &req.output_apk)?;
        (false, false)
    };

    let output_size_bytes = fs::metadata(&req.output_apk)?.len();
    let post_inspect = inspect_apk_with_workspace(
        &req.output_apk,
        req.server_public_key_pem.as_deref(),
        Some(&req.workspace_root),
    )
    .ok();
    let output_16kb_ready = post_inspect
        .as_ref()
        .map(|r| r.structure.all_arm64_libs_16kb_ready)
        .unwrap_or(false);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    info!(
        output = %req.output_apk.display(),
        size_mib = format!("{:.2}", output_size_bytes as f64 / (1024.0 * 1024.0)),
        base_kind = ?inspection.structure.base_kind,
        url = %req.new_server_url,
        rsa_key_updated,
        relocated_string_table,
        applied_stock_delta = ?applied_stock_delta_id,
        stripped_stock_libs_count,
        bridge_injection_mode = %bridge_injection_mode,
        injected_billing_overlay,
        output_16kb_ready,
        aligned,
        signed,
        verified,
        elapsed_ms = format!("{:.1}", elapsed_ms),
        "Patched SIFAS APK"
    );

    Ok(ApkPatchReport {
        output_apk: req.output_apk.clone(),
        output_size_bytes,
        detected_base_kind: inspection.structure.base_kind,
        previous_server_url: inspection.current_server_url,
        new_server_url: effective_metadata_url,
        rsa_key_updated,
        relocated_string_table,
        applied_stock_delta_id,
        stripped_embedded_zip: strip_embedded && inspection.has_embedded_server_zip,
        stripped_stock_libs_count,
        injected_rust_bridge,
        injected_billing_overlay,
        bridge_injection_mode,
        redirected_telemetry_urls,
        aligned,
        signed,
        verified,
        output_16kb_ready,
        elapsed_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_real_apk_and_roundtrips_short_and_long_metadata_urls() {
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let apk = ws.join("LLAS_GL_EMBEDDED.apk");
        let pem = ws.join("publickey.pem");
        if !apk.exists() || !pem.exists() {
            return;
        }

        let report = inspect_apk(&apk, Some(&pem)).unwrap();
        assert_eq!(report.detected_region, "GL");
        assert_eq!(report.server_rsa_matches, Some(true));
        assert!(report.has_embedded_server_zip);

        let mut f = File::open(&apk).unwrap();
        let entries = read_zip_central_directory(&mut f).unwrap();
        let meta_entry = entries
            .iter()
            .find(|e| e.name == IL2CPP_METADATA_ENTRY)
            .unwrap()
            .clone();
        let orig_meta = extract_entry_bytes(&mut f, &meta_entry).unwrap();

        let (short_patched, rsa_ok, relocated_short) =
            patch_il2cpp_metadata(&orig_meta, "http://10.0.0.5:8080", None).unwrap();
        assert!(!rsa_ok);
        assert!(!relocated_short);
        let parsed_short = parse_il2cpp_metadata_literals(&short_patched).unwrap();
        assert_eq!(parsed_short.current_server_url, "http://10.0.0.5:8080");

        let long_url = "https://idolfestive-private-server.local.example.com:8443";
        let xml = RsaKeys::public_key_xml_from_pem(&pem).unwrap();
        let (long_patched, rsa_updated, relocated_long) =
            patch_il2cpp_metadata(&orig_meta, long_url, Some(&xml)).unwrap();
        assert!(rsa_updated);
        assert!(relocated_long);
        let parsed_long = parse_il2cpp_metadata_literals(&long_patched).unwrap();
        assert_eq!(parsed_long.current_server_url, long_url);
        assert_eq!(parsed_long.current_rsa_xml.as_deref(), Some(xml.as_str()));
    }

    #[test]
    fn redirects_real_apk_dex_telemetry_and_passes_dexdump_verification() {
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let apk = ws.join("LLAS_GL_EMBEDDED.apk");
        if !apk.exists() {
            return;
        }

        let mut f = File::open(&apk).unwrap();
        let entries = read_zip_central_directory(&mut f).unwrap();
        let dex_entry = entries
            .iter()
            .find(|e| e.name == "classes.dex")
            .expect("classes.dex in real APK")
            .clone();
        let orig_dex = extract_entry_bytes(&mut f, &dex_entry).unwrap();

        let before = audit_apk_telemetry(&[&orig_dex], None, None);
        assert_eq!(before.redirected_telemetry_count, 0);
        assert_eq!(before.third_party_telemetry_count, 28);

        let (patched_dex, summary) =
            patch_dex_telemetry(&orig_dex, "http://127.0.0.1:8080").expect("patch DEX telemetry");
        assert_eq!(summary.redirected_urls, 28);
        assert!(summary.remapped_string_indices > 0);

        let after = audit_apk_telemetry(&[&patched_dex], None, None);
        assert_eq!(after.third_party_telemetry_count, 0);
        assert_eq!(after.redirected_telemetry_count, 28);

        if let Some(dexdump) = find_in_path("dexdump") {
            let tmp_dex = std::env::temp_dir().join(format!(
                "idolfestive_patched_telemetry_test_{}.dex",
                std::process::id()
            ));
            fs::write(&tmp_dex, &patched_dex).expect("write temp dex");
            let out = Command::new(dexdump)
                .args(["-c"])
                .arg(&tmp_dex)
                .output()
                .expect("run dexdump");
            let _ = fs::remove_file(&tmp_dex);
            assert!(
                out.status.success(),
                "dexdump verification failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn bridge_config_builder_parses_multi_link_list_and_dedupes() {
        let json_str = build_bridge_config_json(
            "http://192.168.1.50:8080/, http://127.0.0.1:8080, http://192.168.1.50:8080",
        );
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed["listen_addr"], "127.0.0.1:18088");
        let eps = parsed["endpoints"].as_array().unwrap();
        assert_eq!(eps.len(), 2);
        assert_eq!(eps[0]["url"], "http://192.168.1.50:8080");
        assert_eq!(eps[1]["url"], "http://127.0.0.1:8080");
    }

    #[test]
    fn inspects_and_patches_real_clean_stock_3_12_0_apk_with_16kb_alignment() {
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let stock_apk = ws.join("Love+Live!+All+Stars_3.12.0_APKPure-Unpatched.apk");
        let pem = ws.join("publickey.pem");
        let (bridge_so, _) = detect_rust_bridge_artifacts(&ws);
        let main_shim = detect_rust_main_shim(&ws);
        let billing_dex = detect_billing_overlay_dex(&ws);
        if !stock_apk.exists() || !pem.exists() || bridge_so.is_none() || main_shim.is_none() {
            return;
        }

        let info = inspect_apk_with_workspace(&stock_apk, Some(&pem), Some(&ws)).unwrap();
        assert_eq!(info.detected_region, "GL");
        assert_eq!(info.structure.base_kind, ApkBaseKind::StockOfficial);
        assert!(!info.structure.has_unity_bridge_dex_hook);
        assert!(!info.structure.has_private_billing_overlay);
        assert!(info.structure.has_armeabi_v7a);
        assert_eq!(info.structure.armeabi_v7a_lib_count, 19);
        assert_eq!(info.structure.firebase_cpp_libs.len(), 6);
        assert_eq!(info.structure.libpenguin_alignment, Some(0x10000));
        assert_eq!(info.structure.eos_crash_patch_status, "stock_delta_ready");
        assert_eq!(
            info.structure.matched_stock_delta_id.as_deref(),
            Some("gl_3.12.0_eos_and_crash_fix")
        );

        let out_apk = std::env::temp_dir().join(format!(
            "idolfestive_stock_3120_patched_test_{}.apk",
            std::process::id()
        ));
        let _ = fs::remove_file(&out_apk);

        let want_billing = billing_dex.is_some();
        let report = patch_apk(&ApkPatchRequest {
            source_apk: stock_apk,
            output_apk: out_apk.clone(),
            workspace_root: ws.clone(),
            new_server_url: "http://192.168.1.50:8080, http://127.0.0.1:8080".into(),
            server_public_key_pem: Some(pem.clone()),
            replace_rsa_key: true,
            strip_embedded_server_zip: true,
            strip_stock_incompatible_libs: true,
            apply_stock_delta: true,
            redirect_telemetry_to_server: true,
            inject_rust_bridge: true,
            bridge_lib_so: bridge_so,
            unpack_lib_so: None,
            main_shim_so: main_shim,
            bridge_config_json: Some(build_bridge_config_json(
                "http://192.168.1.50:8080, http://127.0.0.1:8080",
            )),
            inject_billing_overlay: want_billing,
            billing_overlay_dex: billing_dex,
        })
        .expect("patch real stock 3.12.0 APK");

        assert_eq!(report.detected_base_kind, ApkBaseKind::StockOfficial);
        assert_eq!(
            report.applied_stock_delta_id.as_deref(),
            Some("gl_3.12.0_eos_and_crash_fix")
        );
        assert_eq!(report.bridge_injection_mode, "libmain_trampoline");
        assert_eq!(report.injected_billing_overlay, want_billing);
        assert_eq!(report.stripped_stock_libs_count, 25);
        assert!(report.rsa_key_updated);
        assert!(report.output_16kb_ready, "output APK must be 100% 16 KB ELF ready");
        assert!(report.aligned);
        assert!(report.signed);
        assert!(report.verified);

        let post = inspect_apk_with_workspace(&out_apk, Some(&pem), Some(&ws)).unwrap();
        assert_eq!(post.current_server_url, DEFAULT_BRIDGE_LISTEN_URL);
        assert_eq!(post.server_rsa_matches, Some(true));
        assert!(post.structure.has_libmain_trampoline);
        assert!(post.structure.has_rust_bridge_config);
        assert_eq!(post.structure.has_private_billing_overlay, want_billing);
        assert!(!post.structure.has_armeabi_v7a);
        assert!(post.structure.firebase_cpp_libs.is_empty());
        assert!(post.structure.all_arm64_libs_16kb_ready);
        assert_eq!(post.structure.libpenguin_alignment, Some(0x10000));
        assert_eq!(post.structure.eos_crash_patch_status, "already_patched");
        assert_eq!(post.security_audit.third_party_telemetry_count, 0);

        if want_billing && let Some(dexdump) = find_in_path("dexdump") {
            let mut f = File::open(&out_apk).unwrap();
            let out_entries = read_zip_central_directory(&mut f).unwrap();
            for dex_name in ["classes.dex", "classes2.dex"] {
                let entry = out_entries
                    .iter()
                    .find(|e| e.name == dex_name)
                    .unwrap_or_else(|| panic!("missing {} in patched APK", dex_name))
                    .clone();
                let bytes = extract_entry_bytes(&mut f, &entry).unwrap();
                let tmp_dex = std::env::temp_dir().join(format!(
                    "idolfestive_verify_{}_{}.dex",
                    dex_name.replace('.', "_"),
                    std::process::id()
                ));
                fs::write(&tmp_dex, &bytes).unwrap();
                let out = Command::new(&dexdump)
                    .args(["-c"])
                    .arg(&tmp_dex)
                    .output()
                    .unwrap();
                let _ = fs::remove_file(&tmp_dex);
                assert!(
                    out.status.success(),
                    "dexdump -c failed for {}: {}",
                    dex_name,
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }

        let _ = fs::remove_file(&out_apk);
    }

    #[test]
    fn pure_rust_zip_alignment_satisfies_4b_and_16kb_so_boundaries() {
        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_zipalign_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let src_apk = tmp.join("unaligned_src.apk");
        let dst_apk = tmp.join("aligned_dst.apk");

        // Build a deliberately unaligned synthetic APK ZIP:
        //  - resources.arsc (STORED, unaligned name len -> offset 44, then odd payload)
        //  - lib/arm64-v8a/libexisting.so (STORED, deliberately unaligned)
        //  - classes.dex (DEFLATED)
        let res_bytes = b"ARSC_PAYLOAD_ODD_LEN!".to_vec();
        let existing_so_bytes = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0xAA, 0xBB, 0xCC];
        let old_dex_bytes = b"dex\n035\0old_dex_data".to_vec();
        let new_dex_bytes = b"dex\n035\0patched_dex_data_longer".to_vec();
        let new_so_bytes = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 1, 2, 3, 4, 5];

        {
            let mut f = File::create(&src_apk).unwrap();
            let mut off = 0u64;
            let mut cd = Vec::new();
            let raw_entries: [(&str, u16, &[u8]); 3] = [
                ("resources.arsc", 0, &res_bytes),
                ("lib/arm64-v8a/libexisting.so", 0, &existing_so_bytes),
                ("classes.dex", 8, &old_dex_bytes),
            ];
            for (name, method, plain) in raw_entries {
                let crc = crc32fast::hash(plain);
                let payload = if method == 8 {
                    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                    enc.write_all(plain).unwrap();
                    enc.finish().unwrap()
                } else {
                    plain.to_vec()
                };
                let nb = name.as_bytes();
                let mut lfh = [0u8; 30];
                write_u32_le(&mut lfh, 0, ZIP_LFH_SIG);
                write_u16_le(&mut lfh, 4, 20);
                write_u16_le(&mut lfh, 8, method);
                write_u32_le(&mut lfh, 14, crc);
                write_u32_le(&mut lfh, 18, payload.len() as u32);
                write_u32_le(&mut lfh, 22, plain.len() as u32);
                write_u16_le(&mut lfh, 26, nb.len() as u16);
                f.write_all(&lfh).unwrap();
                f.write_all(nb).unwrap();
                f.write_all(&payload).unwrap();
                cd.push((name, method, crc, payload.len() as u32, plain.len() as u32, off as u32));
                off += 30 + nb.len() as u64 + payload.len() as u64;
            }
            let cd_start = off;
            for (name, method, crc, comp, uncomp, local_off) in &cd {
                let nb = name.as_bytes();
                let mut cdh = [0u8; 46];
                write_u32_le(&mut cdh, 0, ZIP_CDH_SIG);
                write_u16_le(&mut cdh, 4, 20);
                write_u16_le(&mut cdh, 6, 20);
                write_u16_le(&mut cdh, 10, *method);
                write_u32_le(&mut cdh, 16, *crc);
                write_u32_le(&mut cdh, 20, *comp);
                write_u32_le(&mut cdh, 24, *uncomp);
                write_u16_le(&mut cdh, 28, nb.len() as u16);
                write_u32_le(&mut cdh, 42, *local_off);
                f.write_all(&cdh).unwrap();
                f.write_all(nb).unwrap();
                off += 46 + nb.len() as u64;
            }
            let mut eocd = [0u8; 22];
            write_u32_le(&mut eocd, 0, ZIP_EOCD_SIG);
            write_u16_le(&mut eocd, 8, cd.len() as u16);
            write_u16_le(&mut eocd, 10, cd.len() as u16);
            write_u32_le(&mut eocd, 12, (off - cd_start) as u32);
            write_u32_le(&mut eocd, 16, cd_start as u32);
            f.write_all(&eocd).unwrap();
        }

        let before = verify_apk_zip_alignment(&src_apk).unwrap();
        assert!(!before.aligned_16kb_so_ok);

        let mut replacements = std::collections::HashMap::new();
        replacements.insert("classes.dex".to_string(), new_dex_bytes.clone());
        replacements.insert(ARM64_IDOLFESTIVE_SO_ENTRY.to_string(), new_so_bytes.clone());

        repack_apk_streaming(&src_apk, &dst_apk, &replacements, false, false).unwrap();

        let after = verify_apk_zip_alignment(&dst_apk).unwrap();
        assert!(after.aligned_4b_ok, "misaligned: {:?}", after.misaligned_entries);
        assert!(after.aligned_16kb_so_ok, "misaligned: {:?}", after.misaligned_entries);
        assert_eq!(after.stored_so_checked, 2);
        assert_eq!(after.stored_entries_checked, 3);
        assert!(after.misaligned_entries.is_empty());

        // Verify every entry payload round-trips byte-for-byte intact.
        let mut f = File::open(&dst_apk).unwrap();
        let entries = read_zip_central_directory(&mut f).unwrap();
        let read_entry = |name: &str, file: &mut File| {
            let e = entries.iter().find(|e| e.name == name).unwrap().clone();
            extract_entry_bytes(file, &e).unwrap()
        };
        assert_eq!(read_entry("resources.arsc", &mut f), res_bytes);
        assert_eq!(read_entry("lib/arm64-v8a/libexisting.so", &mut f), existing_so_bytes);
        assert_eq!(read_entry(ARM64_IDOLFESTIVE_SO_ENTRY, &mut f), new_so_bytes);
        assert_eq!(read_entry("classes.dex", &mut f), new_dex_bytes);

        // Cross-check with AOSP zipalign -c -P 16 4 when present on host.
        if let Some(zipalign) = find_in_path("zipalign") {
            let out = Command::new(&zipalign)
                .args(["-c", "-P", "16", "4"])
                .arg(&dst_apk)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "host zipalign -c -P 16 4 rejected pure-Rust aligned APK: stdout={} stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let _ = fs::remove_dir_all(&tmp);
    }
}
