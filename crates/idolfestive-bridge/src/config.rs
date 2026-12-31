use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const BRIDGE_CONFIG_FILENAME: &str = "idolfestive_bridge.json";
pub const DEFAULT_BRIDGE_LISTEN_ADDR: &str = "127.0.0.1:18088";
pub const DEFAULT_UPSTREAM_URL: &str = "http://127.0.0.1:8080";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpstreamEndpoint {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub cdn_url: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Normalizes a user-typed server URL, auto-prepending `http://` when a bare `host:port` is given.
pub fn normalize_server_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Server URL cannot be empty.");
    }
    let with_scheme = if trimmed.contains("://") {
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("http://") {
            format!("http://{}", &trimmed[7..])
        } else if lower.starts_with("https://") {
            format!("https://{}", &trimmed[8..])
        } else {
            bail!(
                "Unsupported URL scheme in '{}' (use http:// or https://).",
                trimmed
            );
        }
    } else {
        format!("http://{}", trimmed)
    };
    let clean = with_scheme.trim_end_matches('/').to_string();
    let host_part = clean
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or("");
    if host_part.is_empty() || host_part.contains(char::is_whitespace) {
        bail!("Invalid server URL '{}'. Example: http://192.168.1.50:8080", raw);
    }
    Ok(clean)
}

impl UpstreamEndpoint {
    pub fn normalized_url(&self) -> String {
        normalize_server_url(&self.url)
            .unwrap_or_else(|_| self.url.trim().trim_end_matches('/').to_string())
    }

    pub fn normalized_cdn_url(&self) -> String {
        self.cdn_url
            .as_deref()
            .and_then(|s| {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    normalize_server_url(t).ok()
                }
            })
            .unwrap_or_else(|| self.normalized_url())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeConfig {
    #[serde(default = "default_listen_addr")]
    pub listen_addr: String,
    #[serde(default = "default_endpoints")]
    pub endpoints: Vec<UpstreamEndpoint>,
    /// When None (default), concurrent live probing prioritizes whichever enabled link responds first.
    /// When Some(id), that endpoint is attempted first before racing remaining enabled links.
    #[serde(default)]
    pub pinned_endpoint_id: Option<String>,
    #[serde(default = "default_probe_timeout_ms")]
    pub probe_timeout_ms: u64,
    #[serde(default = "default_request_timeout_ms")]
    pub request_timeout_ms: u64,
    #[serde(default = "default_true")]
    pub block_telemetry: bool,
    /// Capture own-PID Unity C# exceptions and fatal errors from Android logcat and forward them
    /// to `<upstream>/telemetry/unity/error` so they appear in Desktop GUI / Web Admin Crash Reports.
    #[serde(default = "default_true")]
    pub forward_unity_errors: bool,
    #[serde(default = "default_true")]
    pub show_toast_notifications: bool,
    #[serde(default = "default_disconnect_title")]
    pub disconnect_title: String,
    /// Require a self-hosted ALTCHA Proof-of-Work challenge on mutating `/_bridge/api/*` actions.
    #[serde(default = "default_true")]
    pub altcha_enabled: bool,
    #[serde(default = "default_altcha_max_number")]
    pub altcha_max_number: u64,
    /// Enable automatic LAN-only host seeking (TTL=1, never escapes to the public internet)
    /// whenever configured servers are unreachable.
    #[serde(default = "default_true")]
    pub lan_auto_seek: bool,
    /// UDP port used for LAN-only IdolFestive host discovery beacons (default 18089).
    #[serde(default = "default_lan_discovery_port")]
    pub lan_discovery_port: u16,
}

fn default_true() -> bool {
    true
}

fn default_lan_discovery_port() -> u16 {
    crate::lan_seeker::DEFAULT_LAN_DISCOVERY_PORT
}

fn default_altcha_max_number() -> u64 {
    crate::altcha::DEFAULT_BRIDGE_ALTCHA_MAX_NUMBER
}

fn default_listen_addr() -> String {
    DEFAULT_BRIDGE_LISTEN_ADDR.to_string()
}

fn default_probe_timeout_ms() -> u64 {
    1500
}

fn default_request_timeout_ms() -> u64 {
    15_000
}

fn default_disconnect_title() -> String {
    "Server Connection Lost".to_string()
}

fn default_endpoints() -> Vec<UpstreamEndpoint> {
    vec![UpstreamEndpoint {
        id: "termux_local".to_string(),
        name: "Termux / Local Server".to_string(),
        url: DEFAULT_UPSTREAM_URL.to_string(),
        cdn_url: None,
        enabled: true,
    }]
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            listen_addr: default_listen_addr(),
            endpoints: default_endpoints(),
            pinned_endpoint_id: None,
            probe_timeout_ms: default_probe_timeout_ms(),
            request_timeout_ms: default_request_timeout_ms(),
            block_telemetry: true,
            forward_unity_errors: true,
            show_toast_notifications: true,
            disconnect_title: default_disconnect_title(),
            altcha_enabled: true,
            altcha_max_number: default_altcha_max_number(),
            lan_auto_seek: true,
            lan_discovery_port: default_lan_discovery_port(),
        }
    }
}

impl BridgeConfig {
    /// Builds a bridge config containing a primary upstream URL plus automatic Termux localhost fallback.
    pub fn with_endpoints(listen_addr: &str, endpoints: Vec<UpstreamEndpoint>) -> Self {
        let mut cfg = Self::default();
        if !listen_addr.trim().is_empty() {
            cfg.listen_addr = listen_addr.trim().to_string();
        }
        if !endpoints.is_empty() {
            cfg.endpoints = endpoints;
        }
        cfg
    }

    /// Parses a comma- or newline-separated list of server URLs into clean `UpstreamEndpoint` entries.
    pub fn endpoints_from_url_list(raw: &str) -> Vec<UpstreamEndpoint> {
        let mut out = Vec::new();
        for (idx, piece) in raw
            .split([',', '\n', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .enumerate()
        {
            let clean = piece.trim_end_matches('/');
            if !(clean.starts_with("http://") || clean.starts_with("https://")) {
                continue;
            }
            if out
                .iter()
                .any(|e: &UpstreamEndpoint| e.normalized_url().eq_ignore_ascii_case(clean))
            {
                continue;
            }
            let name = if clean.contains("127.0.0.1") || clean.contains("localhost") {
                "Termux / Local Server".to_string()
            } else {
                format!("Server {}", idx + 1)
            };
            let id = format!("srv_{}", idx + 1);
            out.push(UpstreamEndpoint {
                id,
                name,
                url: clean.to_string(),
                cdn_url: None,
                enabled: true,
            });
        }
        if out.is_empty() {
            return default_endpoints();
        }
        out
    }

    pub fn validate(&self) -> Result<()> {
        if self.endpoints.is_empty() {
            bail!("bridge config must contain at least one upstream endpoint");
        }
        for ep in &self.endpoints {
            normalize_server_url(&ep.url).with_context(|| {
                format!("invalid upstream URL '{}' for endpoint '{}'", ep.url, ep.id)
            })?;
        }
        Ok(())
    }

    pub fn normalize_in_place(&mut self) -> Result<()> {
        for ep in &mut self.endpoints {
            ep.url = normalize_server_url(&ep.url)?;
            if let Some(cdn) = ep.cdn_url.as_deref() {
                let trimmed = cdn.trim();
                if trimmed.is_empty() {
                    ep.cdn_url = None;
                } else {
                    ep.cdn_url = Some(normalize_server_url(trimmed)?);
                }
            }
            if ep.name.trim().is_empty() {
                ep.name = "Custom Server".to_string();
            } else {
                ep.name = ep.name.trim().to_string();
            }
        }
        self.validate()
    }

    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<BridgeConfig>(&raw) {
                Ok(cfg) if cfg.validate().is_ok() => cfg,
                _ => Self::default(),
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
        fs::write(&tmp, body)
            .with_context(|| format!("failed writing temporary bridge config {}", tmp.display()))?;
        fs::rename(&tmp, path)
            .with_context(|| format!("failed saving bridge config {}", path.display()))?;
        Ok(())
    }
}

/// Detects the current Android application package name via `/proc/self/cmdline`.
/// Works uniformly across GL (`com.klab.lovelive.allstars.global`), JP (`com.klab.lovelive.allstars`),
/// and any future standalone wrapper package without hardcoding separate `.so` builds.
pub fn detect_android_package_name() -> Option<String> {
    let raw = fs::read("/proc/self/cmdline").ok()?;
    let first = raw.split(|&b| b == 0).next()?;
    let s = std::str::from_utf8(first).ok()?.trim();
    if s.is_empty() || !s.contains('.') || s.contains('/') {
        return None;
    }
    Some(s.to_string())
}

/// Resolves the preferred writable path for `idolfestive_bridge.json` on Android or Linux.
pub fn resolve_default_config_path() -> PathBuf {
    if let Ok(env_path) = std::env::var("IDOLFESTIVE_BRIDGE_CONFIG") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(pkg) = detect_android_package_name() {
        let ext_files = PathBuf::from(format!(
            "/storage/emulated/0/Android/data/{}/files/{}",
            pkg, BRIDGE_CONFIG_FILENAME
        ));
        if ext_files.exists() {
            return ext_files;
        }
        let internal_files = PathBuf::from(format!(
            "/data/user/0/{}/files/{}",
            pkg, BRIDGE_CONFIG_FILENAME
        ));
        if internal_files.exists() || internal_files.parent().is_some_and(|p| p.exists()) {
            return internal_files;
        }
        return ext_files;
    }
    PathBuf::from(BRIDGE_CONFIG_FILENAME)
}

/// Extracts `assets/idolfestive_bridge.json` directly from an APK ZIP archive (supports STORED and DEFLATE).
pub fn extract_bridge_config_from_apk(apk_path: &Path) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = fs::File::open(apk_path).ok()?;
    let len = f.metadata().ok()?.len();
    if len < 22 {
        return None;
    }
    let tail_len = len.min(65_557) as usize;
    f.seek(SeekFrom::Start(len - tail_len as u64)).ok()?;
    let mut tail = vec![0u8; tail_len];
    f.read_exact(&mut tail).ok()?;

    let mut eocd = None;
    for pos in (0..=tail_len - 22).rev() {
        if u32::from_le_bytes(tail[pos..pos + 4].try_into().ok()?) == 0x0605_4B50 {
            let comment_len = u16::from_le_bytes(tail[pos + 20..pos + 22].try_into().ok()?) as usize;
            if pos + 22 + comment_len == tail_len {
                eocd = Some(pos);
                break;
            }
        }
    }
    let eocd = eocd?;
    let cd_size = u32::from_le_bytes(tail[eocd + 12..eocd + 16].try_into().ok()?) as usize;
    let cd_offset = u32::from_le_bytes(tail[eocd + 16..eocd + 20].try_into().ok()?) as u64;
    if cd_size > 16 * 1024 * 1024 {
        return None;
    }

    f.seek(SeekFrom::Start(cd_offset)).ok()?;
    let mut cd = vec![0u8; cd_size];
    f.read_exact(&mut cd).ok()?;

    let target = format!("assets/{}", BRIDGE_CONFIG_FILENAME);
    let mut cur = 0usize;
    while cur + 46 <= cd.len() {
        if u32::from_le_bytes(cd[cur..cur + 4].try_into().ok()?) != 0x0201_4B50 {
            break;
        }
        let method = u16::from_le_bytes(cd[cur + 10..cur + 12].try_into().ok()?);
        let comp_size = u32::from_le_bytes(cd[cur + 20..cur + 24].try_into().ok()?) as usize;
        let uncomp_size = u32::from_le_bytes(cd[cur + 24..cur + 28].try_into().ok()?) as usize;
        let name_len = u16::from_le_bytes(cd[cur + 28..cur + 30].try_into().ok()?) as usize;
        let extra_len = u16::from_le_bytes(cd[cur + 30..cur + 32].try_into().ok()?) as usize;
        let comment_len = u16::from_le_bytes(cd[cur + 32..cur + 34].try_into().ok()?) as usize;
        let lfh_off = u32::from_le_bytes(cd[cur + 42..cur + 46].try_into().ok()?) as u64;
        let name_end = cur + 46 + name_len;
        if name_end + extra_len + comment_len > cd.len() {
            break;
        }
        if let Ok(name) = std::str::from_utf8(&cd[cur + 46..name_end])
            && name == target
            && comp_size <= 2 * 1024 * 1024
            && uncomp_size <= 2 * 1024 * 1024
        {
            f.seek(SeekFrom::Start(lfh_off)).ok()?;
            let mut lfh = [0u8; 30];
            f.read_exact(&mut lfh).ok()?;
            let l_name = u16::from_le_bytes([lfh[26], lfh[27]]) as u64;
            let l_extra = u16::from_le_bytes([lfh[28], lfh[29]]) as u64;
            f.seek(SeekFrom::Start(lfh_off + 30 + l_name + l_extra)).ok()?;
            let mut raw = vec![0u8; comp_size];
            f.read_exact(&mut raw).ok()?;
            return match method {
                0 => Some(raw),
                8 => {
                    let mut dec = flate2::read::DeflateDecoder::new(&raw[..]);
                    let mut out = Vec::with_capacity(uncomp_size);
                    dec.read_to_end(&mut out).ok()?;
                    Some(out)
                }
                _ => None,
            };
        }
        cur = name_end + extra_len + comment_len;
    }
    None
}

/// On clean stock APKs loaded via `libmain.so` trampoline (without `libUnpackIdolFestive.so`),
/// locates our running APK in `/proc/self/maps` and seeds `assets/idolfestive_bridge.json` once
/// if `dest` does not exist yet. Never overwrites existing user edits.
pub fn seed_bridge_config_from_running_apk_if_missing(dest: &Path) -> bool {
    if dest.exists() {
        return false;
    }
    let Ok(maps) = fs::read_to_string("/proc/self/maps") else {
        return false;
    };
    let pkg = detect_android_package_name();
    let mut apk_paths: Vec<PathBuf> = Vec::new();
    for line in maps.lines() {
        let Some(path_part) = line.split_whitespace().last() else {
            continue;
        };
        if !path_part.ends_with(".apk") || !path_part.starts_with('/') {
            continue;
        }
        if let Some(ref p) = pkg
            && !path_part.contains(p)
            && !path_part.contains("/data/app/")
        {
            continue;
        }
        let pb = PathBuf::from(path_part);
        if !apk_paths.contains(&pb) {
            apk_paths.push(pb);
        }
    }
    for apk in apk_paths {
        if let Some(bytes) = extract_bridge_config_from_apk(&apk)
            && serde_json::from_slice::<BridgeConfig>(&bytes).is_ok()
        {
            if let Some(parent) = dest.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = fs::create_dir_all(parent);
            }
            if fs::write(dest, &bytes).is_ok() {
                return true;
            }
        }
    }
    false
}
