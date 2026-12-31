use anyhow::{Context as _, Result, bail};
use idolfestive_core::{ResolvedPaths, RuntimeConfig};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const STREAM_CHUNK_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct PushSelection {
    pub gl_masterdata: bool,
    pub static_dbs: bool,
    pub server_init_jsons: bool,
    pub rsa_keys: bool,
    pub stages: bool,
    pub jp_masterdata: bool,
    pub offline_cdn_tar: bool,
    pub userdata_db: bool,
}

impl Default for PushSelection {
    fn default() -> Self {
        Self {
            gl_masterdata: true,
            static_dbs: true,
            server_init_jsons: true,
            rsa_keys: true,
            stages: true,
            jp_masterdata: false,
            offline_cdn_tar: false,
            userdata_db: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushFileItem {
    pub local_path: PathBuf,
    pub remote_rel_path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Default)]
pub struct PushProgress {
    pub active: bool,
    pub phase: String,
    pub current_file: String,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_sent: u64,
    pub bytes_total: u64,
    pub elapsed_secs: f64,
}

impl PushProgress {
    pub fn fraction(&self) -> f32 {
        if self.bytes_total == 0 {
            if self.files_total == 0 {
                0.0
            } else {
                (self.files_done as f32 / self.files_total as f32).clamp(0.0, 1.0)
            }
        } else {
            (self.bytes_sent as f64 / self.bytes_total as f64).clamp(0.0, 1.0) as f32
        }
    }

    pub fn speed_mib_per_sec(&self) -> f64 {
        if self.elapsed_secs <= 0.05 {
            0.0
        } else {
            (self.bytes_sent as f64 / (1024.0 * 1024.0)) / self.elapsed_secs
        }
    }
}

#[derive(Debug, Clone)]
pub struct PushReport {
    pub files_pushed: usize,
    pub bytes_pushed: u64,
    pub elapsed_secs: f64,
    pub cancelled: bool,
}

/// Finds a built Android Server APK inside `dist/android/` (prefers release over debug).
pub fn find_built_server_apk(workspace_root: &Path) -> Option<PathBuf> {
    let dist_dir = workspace_root.join("dist").join("android");
    for name in [
        "idolfestive-server-release.apk",
        "idolfestive-server-debug.apk",
    ] {
        let candidate = dist_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Finds a local offline SIFAS CDN `.tar` archive configured in `config.json` or stored in the workspace.
pub fn find_local_cdn_tar(
    workspace_root: &Path,
    config: Option<&RuntimeConfig>,
) -> Option<PathBuf> {
    if let Some(cfg) = config {
        let configured = cfg.local_cdn_path.trim();
        if !configured.is_empty() {
            let p = PathBuf::from(configured);
            let resolved = if p.is_absolute() {
                p
            } else {
                workspace_root.join(p)
            };
            if resolved.is_file()
                && resolved
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("tar"))
            {
                return Some(resolved);
            }
            if resolved.is_dir()
                && let Some(found) = largest_sifas_tar_in_dir(&resolved)
            {
                return Some(found);
            }
        }
    }

    largest_sifas_tar_in_dir(workspace_root)
}

fn largest_sifas_tar_in_dir(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("sifas-") && lower.ends_with(".tar") {
            let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if best.as_ref().is_none_or(|(best_len, _)| len > *best_len) {
                best = Some((len, path));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Collects every file matching `selection` from the resolved desktop workspace,
/// mapped to its allowlisted Android workspace relative path.
pub fn collect_push_files(
    paths: &ResolvedPaths,
    config: Option<&RuntimeConfig>,
    selection: &PushSelection,
) -> Result<Vec<PushFileItem>> {
    let mut items = Vec::new();

    if selection.rsa_keys {
        push_single_if_exists(
            &mut items,
            &paths.private_key_pem.selected_path,
            "privatekey.pem",
        )?;
        push_single_if_exists(
            &mut items,
            &paths.public_key_pem.selected_path,
            "publickey.pem",
        )?;
    }

    if selection.gl_masterdata
        && let Some(gl) = &paths.gl_db_dir
    {
        collect_dir_recursive(&mut items, &gl.selected_path, "assets/db/gl")?;
    }

    if selection.jp_masterdata
        && let Some(jp) = &paths.jp_db_dir
    {
        collect_dir_recursive(&mut items, &jp.selected_path, "assets/db/jp")?;
    }

    if selection.stages
        && let Some(stages) = &paths.stages_dir
    {
        collect_dir_recursive(&mut items, &stages.selected_path, "assets/stages")?;
    }

    if selection.static_dbs {
        collect_dir_recursive(&mut items, &paths.static_dir.selected_path, "static")?;
    }

    if selection.server_init_jsons
        && let Some(ref init_dir) = paths.server_init_jsons_dir
    {
        collect_dir_recursive(&mut items, &init_dir.selected_path, "server init jsons")?;
    }

    if selection.userdata_db {
        push_single_if_exists(&mut items, &paths.userdata_db, "userdata.db")?;
    }

    if selection.offline_cdn_tar
        && let Some(tar_path) = find_local_cdn_tar(&paths.workspace_root, config)
    {
        let raw_name = tar_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("sifas-offline-cdn.tar");
        let target_name = if raw_name.starts_with("sifas-") && raw_name.ends_with(".tar") {
            raw_name.to_string()
        } else {
            format!("sifas-{}", raw_name)
        };
        push_single_if_exists(&mut items, &tar_path, &target_name)?;
    }

    items.sort_by(|a, b| a.remote_rel_path.cmp(&b.remote_rel_path));
    Ok(items)
}

fn push_single_if_exists(
    out: &mut Vec<PushFileItem>,
    local_path: &Path,
    remote_rel: &str,
) -> Result<()> {
    if !local_path.is_file() {
        return Ok(());
    }
    let size_bytes = fs::metadata(local_path)
        .with_context(|| format!("failed reading metadata for {}", local_path.display()))?
        .len();
    out.push(PushFileItem {
        local_path: local_path.to_path_buf(),
        remote_rel_path: remote_rel.to_string(),
        size_bytes,
    });
    Ok(())
}

fn collect_dir_recursive(
    out: &mut Vec<PushFileItem>,
    root_dir: &Path,
    remote_prefix: &str,
) -> Result<()> {
    if !root_dir.is_dir() {
        return Ok(());
    }
    let mut stack = vec![(root_dir.to_path_buf(), String::new())];
    while let Some((dir, rel_sub)) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .with_context(|| format!("failed reading directory {}", dir.display()))?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
                continue;
            };
            if name.starts_with('.') || name.ends_with(".tmp") || name.ends_with(".import.tmp") {
                continue;
            }
            let next_sub = if rel_sub.is_empty() {
                name
            } else {
                format!("{}/{}", rel_sub, name)
            };
            let meta = match fs::metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.is_dir() {
                stack.push((path, next_sub));
            } else if meta.is_file() {
                out.push(PushFileItem {
                    local_path: path,
                    remote_rel_path: format!("{}/{}", remote_prefix, next_sub),
                    size_bytes: meta.len(),
                });
            }
        }
    }
    Ok(())
}

/// Percent-encodes a query parameter value while preserving `/` path separators and unreserved chars.
pub fn percent_encode_query_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for byte in input.bytes() {
        let unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/');
        if unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

/// Verifies that the Android IdolFestive Import Receiver is reachable on `127.0.0.1:<port>`.
pub fn probe_import_receiver(port: u16) -> Result<String> {
    let addr: SocketAddr = format!("127.0.0.1:{}", port).parse()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).with_context(|| {
        format!(
            "cannot connect to 127.0.0.1:{}. Make sure the Import Receiver is running on the phone and ADB forward is active.",
            port
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let req = format!(
        "GET /import/status HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        port
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;

    let (status, body) = read_http_response(&mut stream)?;
    if status != 200 {
        bail!(
            "Import Receiver status check failed (HTTP {}): {}",
            status,
            body.trim()
        );
    }
    if !body.contains("idolfestive-import-receiver") {
        bail!(
            "Port {} responded with HTTP 200, but it is not the IdolFestive Import Receiver",
            port
        );
    }
    Ok(body)
}

/// Streams a single file directly over HTTP/1.1 PUT with constant 256 KiB memory overhead.
pub fn stream_file_to_receiver<F>(
    port: u16,
    pin: &str,
    item: &PushFileItem,
    cancel: &AtomicBool,
    mut on_chunk: F,
) -> Result<u64>
where
    F: FnMut(u64),
{
    let mut file = File::open(&item.local_path)
        .with_context(|| format!("failed opening {}", item.local_path.display()))?;
    let total_len = file
        .metadata()
        .with_context(|| format!("failed stat {}", item.local_path.display()))?
        .len();

    let addr: SocketAddr = format!("127.0.0.1:{}", port).parse()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .with_context(|| format!("failed connecting to 127.0.0.1:{}", port))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(180)));

    let encoded_path = percent_encode_query_value(&item.remote_rel_path);
    let header = format!(
        "PUT /import/upload?path={encoded_path} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         X-Import-Pin: {pin}\r\n\
         Content-Type: application/octet-stream\r\n\
         Content-Length: {total_len}\r\n\
         Connection: close\r\n\r\n",
        encoded_path = encoded_path,
        port = port,
        pin = pin.trim(),
        total_len = total_len,
    );
    stream.write_all(header.as_bytes())?;

    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut sent = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("Transfer cancelled by user");
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n])?;
        sent += n as u64;
        on_chunk(n as u64);
    }
    stream.flush()?;

    let (status, body) = read_http_response(&mut stream)?;
    if status == 200 {
        return Ok(sent);
    }
    if status == 403 {
        bail!("Rejected by phone (HTTP 403): invalid 6-digit pairing PIN");
    }
    bail!(
        "Phone rejected '{}' (HTTP {}): {}",
        item.remote_rel_path,
        status,
        body.trim()
    );
}

/// Pushes all `items` sequentially over an already-forwarded localhost port, updating `progress`.
pub fn push_items_over_port(
    port: u16,
    pin: &str,
    items: &[PushFileItem],
    progress: Arc<Mutex<PushProgress>>,
    cancel: Arc<AtomicBool>,
) -> Result<PushReport> {
    let pin_trimmed = pin.trim();
    if pin_trimmed.len() != 6 || !pin_trimmed.bytes().all(|b| b.is_ascii_digit()) {
        bail!("Pairing PIN must be exactly 6 digits");
    }
    if items.is_empty() {
        bail!("No workspace files matched the selected categories");
    }

    let total_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();
    let started = Instant::now();

    {
        let mut p = progress.lock().unwrap();
        p.active = true;
        p.phase = format!("Verifying phone receiver on 127.0.0.1:{}", port);
        p.current_file.clear();
        p.files_done = 0;
        p.files_total = items.len();
        p.bytes_sent = 0;
        p.bytes_total = total_bytes;
        p.elapsed_secs = 0.0;
    }

    probe_import_receiver(port)?;

    let mut cumulative_bytes = 0u64;
    let mut files_pushed = 0usize;

    for (idx, item) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            let mut p = progress.lock().unwrap();
            p.active = false;
            p.phase = "Cancelled".to_string();
            return Ok(PushReport {
                files_pushed,
                bytes_pushed: cumulative_bytes,
                elapsed_secs: started.elapsed().as_secs_f64(),
                cancelled: true,
            });
        }

        {
            let mut p = progress.lock().unwrap();
            p.phase = format!("Streaming file {} of {}", idx + 1, items.len());
            p.current_file = item.remote_rel_path.clone();
            p.files_done = idx;
            p.elapsed_secs = started.elapsed().as_secs_f64();
        }

        let mut last_ui_tick = Instant::now();
        let sent = stream_file_to_receiver(port, pin_trimmed, item, &cancel, |chunk| {
            cumulative_bytes += chunk;
            if last_ui_tick.elapsed() >= Duration::from_millis(80) {
                if let Ok(mut p) = progress.lock() {
                    p.bytes_sent = cumulative_bytes;
                    p.elapsed_secs = started.elapsed().as_secs_f64();
                }
                last_ui_tick = Instant::now();
            }
        })?;
        let _ = sent;
        files_pushed += 1;

        if let Ok(mut p) = progress.lock() {
            p.files_done = files_pushed;
            p.bytes_sent = cumulative_bytes;
            p.elapsed_secs = started.elapsed().as_secs_f64();
        }
    }

    let elapsed_secs = started.elapsed().as_secs_f64();
    if let Ok(mut p) = progress.lock() {
        p.active = false;
        p.phase = "Completed".to_string();
        p.files_done = files_pushed;
        p.bytes_sent = cumulative_bytes;
        p.elapsed_secs = elapsed_secs;
    }

    Ok(PushReport {
        files_pushed,
        bytes_pushed: cumulative_bytes,
        elapsed_secs,
        cancelled: false,
    })
}

fn read_http_response(stream: &mut TcpStream) -> Result<(u16, String)> {
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    let n = reader.read_line(&mut status_line)?;
    if n == 0 {
        bail!("connection closed before receiving HTTP status line");
    }
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .with_context(|| format!("malformed HTTP status line: {}", status_line.trim()))?;

    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
            && let Ok(len) = v.trim().parse::<usize>()
        {
            content_length = Some(len);
        }
    }

    let mut body = Vec::new();
    if let Some(len) = content_length {
        let capped = len.min(64 * 1024);
        body.resize(capped, 0);
        reader.read_exact(&mut body)?;
    } else {
        let mut limited = reader.take(64 * 1024);
        limited.read_to_end(&mut body)?;
    }

    Ok((status, String::from_utf8_lossy(&body).to_string()))
}

pub fn format_bytes_human(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn percent_encodes_spaces_and_preserves_slashes() {
        assert_eq!(
            percent_encode_query_value("server init jsons/gacha.json"),
            "server%20init%20jsons/gacha.json"
        );
        assert_eq!(
            percent_encode_query_value("assets/db/gl/masterdata_en.db"),
            "assets/db/gl/masterdata_en.db"
        );
    }

    #[test]
    fn streams_files_and_validates_pin_against_mock_receiver() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected_pin = "482913";

        let received = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let received_srv = received.clone();

        let srv = thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut sock, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(sock.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                let mut content_len = 0usize;
                let mut pin_hdr = String::new();
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h == "\r\n" || h == "\n" || h.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.trim().eq_ignore_ascii_case("x-import-pin") {
                            pin_hdr = v.trim().to_string();
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }

                if req_line.starts_with("GET /import/status") {
                    let resp = r#"{"status":"ready","service":"idolfestive-import-receiver"}"#;
                    let http = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp.len(),
                        resp
                    );
                    sock.write_all(http.as_bytes()).unwrap();
                } else if pin_hdr != expected_pin {
                    let resp = r#"{"status":"error","error":"bad pin"}"#;
                    let http = format!(
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp.len(),
                        resp
                    );
                    sock.write_all(http.as_bytes()).unwrap();
                } else {
                    let path_part = req_line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("")
                        .to_string();
                    received_srv.lock().unwrap().push((path_part, body));
                    let resp = r#"{"status":"ok"}"#;
                    let http = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp.len(),
                        resp
                    );
                    sock.write_all(http.as_bytes()).unwrap();
                }
            }
        });

        let tmp_dir = std::env::temp_dir().join(format!("idolfestive_push_test_{}", port));
        let _ = fs::create_dir_all(&tmp_dir);
        let f1 = tmp_dir.join("gacha.json");
        let f2 = tmp_dir.join("privatekey.pem");
        let payload1 = vec![b'A'; 300_000];
        let payload2 = b"-----BEGIN PRIVATE KEY-----\nTEST\n-----END PRIVATE KEY-----\n".to_vec();
        fs::write(&f1, &payload1).unwrap();
        fs::write(&f2, &payload2).unwrap();

        let items = vec![
            PushFileItem {
                local_path: f1.clone(),
                remote_rel_path: "server init jsons/gacha.json".to_string(),
                size_bytes: payload1.len() as u64,
            },
            PushFileItem {
                local_path: f2.clone(),
                remote_rel_path: "privatekey.pem".to_string(),
                size_bytes: payload2.len() as u64,
            },
        ];

        // 1. Valid 6-digit PIN succeeds for both files (1 GET + 2 PUT = 3 requests)
        let progress = Arc::new(Mutex::new(PushProgress::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let report =
            push_items_over_port(port, expected_pin, &items, progress.clone(), cancel.clone())
                .unwrap();
        assert_eq!(report.files_pushed, 2);
        assert_eq!(
            report.bytes_pushed,
            (payload1.len() + payload2.len()) as u64
        );
        assert!(!report.cancelled);

        let rec = received.lock().unwrap();
        assert_eq!(rec.len(), 2);
        assert_eq!(
            rec[0].0,
            "/import/upload?path=server%20init%20jsons/gacha.json"
        );
        assert_eq!(rec[0].1.len(), payload1.len());
        assert_eq!(rec[1].0, "/import/upload?path=privatekey.pem");
        assert_eq!(rec[1].1, payload2);

        // 2. Wrong PIN triggers HTTP 403 error (4th request)
        let err = stream_file_to_receiver(port, "000000", &items[1], &cancel, |_| {}).unwrap_err();
        assert!(err.to_string().contains("403"));

        let _ = srv.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
