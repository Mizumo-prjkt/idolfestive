use crate::config::detect_android_package_name;
use crate::router::BridgeState;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

pub const MAX_RECENT_UNITY_ERRORS: usize = 30;
const MAX_BATCH_LINES: usize = 120;
const MAX_BATCH_BYTES: usize = 24 * 1024;
const DEDUP_COOLDOWN: Duration = Duration::from_secs(45);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_REPORTS_PER_MINUTE: usize = 20;

#[derive(Debug, Clone, Serialize)]
pub struct UnityErrorReport {
    pub captured_at_ms: i64,
    pub tag: String,
    pub summary: String,
    pub last_rpc: Option<String>,
    pub body: String,
    pub forwarded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLogLine {
    pub level: char,
    pub tag: String,
    pub message: String,
}

/// Parses an Android `logcat -v time` or `logcat -v threadtime` line.
/// Examples:
/// - `12-02 22:15:01.123 E/Unity   (12345): KeyNotFoundException: The given key '101' was not present`
/// - `12-02 22:15:01.123 12345 12360 E Unity   : NullReferenceException`
pub fn parse_logcat_line(raw: &str) -> Option<ParsedLogLine> {
    let line = raw.trim_end_matches(['\r', '\n']);
    if line.is_empty() || line.starts_with("--------- beginning of") {
        return None;
    }

    // Format 1: `-v time` -> `MM-DD HH:MM:SS.mmm L/Tag(PID): msg`
    if let Some(colon_idx) = line.find("): ") {
        let head = &line[..colon_idx];
        let msg = &line[colon_idx + 3..];
        if let Some(slash_idx) = head.find('/')
            && slash_idx >= 1
        {
            let level = head.as_bytes()[slash_idx - 1] as char;
            if matches!(level, 'V' | 'D' | 'I' | 'W' | 'E' | 'F' | 'A') {
                let tag_part = &head[slash_idx + 1..];
                let tag = tag_part
                    .split('(')
                    .next()
                    .unwrap_or(tag_part)
                    .trim()
                    .to_string();
                if !tag.is_empty() {
                    return Some(ParsedLogLine {
                        level,
                        tag,
                        message: msg.to_string(),
                    });
                }
            }
        }
    }

    // Format 2: `-v threadtime` -> `MM-DD HH:MM:SS.mmm PID TID L Tag : msg`
    let mut parts = line.split_whitespace();
    let _date = parts.next()?;
    let _time = parts.next()?;
    let _pid = parts.next()?;
    let _tid = parts.next()?;
    let level_tok = parts.next()?;
    if level_tok.len() == 1 {
        let level = level_tok.chars().next()?;
        if matches!(level, 'V' | 'D' | 'I' | 'W' | 'E' | 'F' | 'A') {
            if let Some(colon_pos) = line.find(": ") {
                let before_colon = &line[..colon_pos];
                let tag = before_colon
                    .rsplit_once(level_tok)
                    .map(|(_, t)| t.trim())
                    .unwrap_or("")
                    .to_string();
                if !tag.is_empty() {
                    return Some(ParsedLogLine {
                        level,
                        tag,
                        message: line[colon_pos + 2..].to_string(),
                    });
                }
            }
        }
    }

    None
}

fn is_unity_exception_marker(msg: &str) -> bool {
    let markers = [
        "Exception:",
        "NullReferenceException",
        "KeyNotFoundException",
        "ArgumentException",
        "ArgumentNullException",
        "FormatException",
        "IndexOutOfRangeException",
        "InvalidOperationException",
        "MissingMethodException",
        "TypeLoadException",
        "JsonReaderException",
        "JsonSerializationException",
        "Il2CppException",
        "Fatal signal",
        "SIGSEGV",
        "SIGABRT",
        "SIGBUS",
        "backtrace:",
    ];
    markers.iter().any(|m| msg.contains(m))
}

fn is_stack_continuation(msg: &str) -> bool {
    let t = msg.trim_start();
    t.starts_with("at ")
        || t.starts_with("Rethrow as ")
        || t.starts_with("UnityEngine.")
        || t.starts_with("(Filename:")
        || t.starts_with("#0")
        || t.starts_with("#1")
        || t.starts_with("#2")
        || t.starts_with("Caused by:")
        || t.starts_with("... ")
}

fn is_ignorable_standalone_line(msg: &str) -> bool {
    let t = msg.trim();
    t.is_empty()
        || t.starts_with("(Filename:")
        || t == "--- End of stack trace from previous location where exception was thrown ---"
}

/// Decides whether a parsed logcat line should be captured by the Unity error collector.
pub fn should_capture_line(parsed: &ParsedLogLine, in_batch: bool) -> bool {
    if parsed.tag.eq_ignore_ascii_case("IdolFestiveBridge") {
        return false;
    }
    let watched_tag = matches!(
        parsed.tag.as_str(),
        "Unity" | "AndroidRuntime" | "CRASH" | "DEBUG" | "libc" | "il2cpp"
    );
    if watched_tag && matches!(parsed.level, 'E' | 'F' | 'A') {
        if !in_batch && is_ignorable_standalone_line(&parsed.message) {
            return false;
        }
        return true;
    }
    if is_unity_exception_marker(&parsed.message) {
        return true;
    }
    in_batch && watched_tag && is_stack_continuation(&parsed.message)
}

fn normalize_signature(summary: &str) -> String {
    let mut out = String::with_capacity(summary.len().min(128));
    let bytes = summary.as_bytes();
    let mut i = 0;
    while i < bytes.len() && out.len() < 128 {
        if i + 2 <= bytes.len() && bytes[i] == b'0' && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X')
        {
            out.push_str("0x*");
            i += 2;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out.trim().to_string()
}

pub struct UnityErrorBatcher {
    current_tag: String,
    current_summary: String,
    current_lines: Vec<String>,
    current_bytes: usize,
    last_line_at: Option<Instant>,
    recent_signatures: HashMap<String, Instant>,
    sent_timestamps: Vec<Instant>,
}

impl Default for UnityErrorBatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl UnityErrorBatcher {
    pub fn new() -> Self {
        Self {
            current_tag: String::new(),
            current_summary: String::new(),
            current_lines: Vec::new(),
            current_bytes: 0,
            last_line_at: None,
            recent_signatures: HashMap::new(),
            sent_timestamps: Vec::new(),
        }
    }

    pub fn has_pending(&self) -> bool {
        !self.current_lines.is_empty()
    }

    pub fn last_line_at(&self) -> Option<Instant> {
        self.last_line_at
    }

    /// Feeds one raw logcat line. May return a completed `(tag, summary, body)` batch if a new
    /// distinct error header begins or the buffer reached its size/line cap.
    pub fn push_raw_line(&mut self, raw: &str, now: Instant) -> Option<(String, String, String)> {
        let parsed = parse_logcat_line(raw)?;
        if !should_capture_line(&parsed, self.has_pending()) {
            return None;
        }

        let mut flushed = None;
        let starts_new_error = self.has_pending()
            && !is_stack_continuation(&parsed.message)
            && is_unity_exception_marker(&parsed.message);
        if starts_new_error {
            flushed = self.flush(now);
        }

        if self.current_lines.is_empty() {
            self.current_tag = parsed.tag.clone();
            self.current_summary = parsed.message.trim().chars().take(160).collect();
        }
        let formatted = format!("[{}/{}] {}", parsed.level, parsed.tag, parsed.message);
        self.current_bytes += formatted.len() + 1;
        self.current_lines.push(formatted);
        self.last_line_at = Some(now);

        if self.current_lines.len() >= MAX_BATCH_LINES || self.current_bytes >= MAX_BATCH_BYTES {
            return self.flush(now).or(flushed);
        }
        flushed
    }

    /// Flushes the current batch, applying per-signature deduplication and per-minute rate limiting.
    pub fn flush(&mut self, now: Instant) -> Option<(String, String, String)> {
        if self.current_lines.is_empty() {
            return None;
        }
        let tag = std::mem::take(&mut self.current_tag);
        let summary = std::mem::take(&mut self.current_summary);
        let lines = std::mem::take(&mut self.current_lines);
        self.current_bytes = 0;
        self.last_line_at = None;

        if summary.trim().is_empty() {
            return None;
        }

        // Prune expired dedup & rate-limit windows.
        self.recent_signatures
            .retain(|_, ts| now.saturating_duration_since(*ts) < DEDUP_COOLDOWN);
        self.sent_timestamps
            .retain(|ts| now.saturating_duration_since(*ts) < RATE_WINDOW);

        let sig = format!("{}:{}", tag, normalize_signature(&summary));
        if self.recent_signatures.contains_key(&sig) {
            return None;
        }
        if self.sent_timestamps.len() >= MAX_REPORTS_PER_MINUTE {
            return None;
        }

        self.recent_signatures.insert(sig, now);
        self.sent_timestamps.push(now);
        Some((tag, summary, lines.join("\n")))
    }
}

pub fn format_unity_error_payload(
    tag: &str,
    summary: &str,
    body: &str,
    package_name: Option<&str>,
    last_rpc: Option<&str>,
) -> String {
    let pkg = package_name.unwrap_or("unknown");
    let rpc = last_rpc.unwrap_or("-");
    format!(
        "[Unity Error] {summary}\nPackage: {pkg} | PID: {} | Tag: {tag} | Last RPC: {rpc}\n----------------------------------------\n{body}\n",
        std::process::id()
    )
}

pub async fn record_and_forward_unity_error(
    state: &Arc<BridgeState>,
    tag: String,
    summary: String,
    raw_body: String,
) -> UnityErrorReport {
    let last_rpc = state.last_rpc_path.read().clone();
    let pkg = detect_android_package_name();
    let payload = format_unity_error_payload(
        &tag,
        &summary,
        &raw_body,
        pkg.as_deref(),
        last_rpc.as_deref(),
    );

    let forward_enabled = state.config.read().forward_unity_errors;
    let mut forwarded = false;
    if forward_enabled
        && let Some(ep) = state.active_endpoint()
    {
        let base = ep.normalized_url();
        let url = format!("{}/telemetry/unity/error", base);
        let mut req = state
            .http_client
            .post(&url)
            .header("content-type", "text/plain; charset=utf-8")
            .body(payload.clone());
        if let Some(ref p) = pkg {
            req = req.header("x-idolfestive-app-id", p);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                forwarded = true;
            }
            Ok(resp) => {
                state.notifier.log_warn(&format!(
                    "Unity error upload returned HTTP {}",
                    resp.status().as_u16()
                ));
            }
            Err(err) => {
                state
                    .notifier
                    .log_warn(&format!("Unity error upload failed: {}", err));
            }
        }
    }

    let captured_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let report = UnityErrorReport {
        captured_at_ms,
        tag,
        summary,
        last_rpc,
        body: payload,
        forwarded,
    };
    {
        let mut ring = state.recent_unity_errors.write();
        ring.push_front(report.clone());
        while ring.len() > MAX_RECENT_UNITY_ERRORS {
            ring.pop_back();
        }
    }
    report
}

/// Spawns an Android own-PID logcat watcher that captures Unity errors / C# exceptions / fatal
/// runtime crashes and ships them to `<upstream>/telemetry/unity/error`.
#[cfg(target_os = "android")]
pub fn spawn_unity_error_collector(
    state: Arc<BridgeState>,
    shutdown: Arc<Notify>,
) -> tokio::task::JoinHandle<()> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};

    tokio::spawn(async move {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_reader = stop_flag.clone();
        let notifier = state.notifier.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();

        let _reader_thread = std::thread::Builder::new()
            .name("idolfestive-unity-logcat".to_string())
            .spawn(move || {
                let pid = std::process::id().to_string();
                let mut backoff = Duration::from_secs(2);
                while !stop_reader.load(Ordering::Relaxed) {
                    let child_res = Command::new("/system/bin/logcat")
                        .args([
                            "--pid",
                            &pid,
                            "-v",
                            "time",
                            "-T",
                            "1",
                            "Unity:E",
                            "AndroidRuntime:E",
                            "CRASH:E",
                            "DEBUG:F",
                            "libc:F",
                            "*:S",
                        ])
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn();

                    let mut child = match child_res {
                        Ok(c) => {
                            backoff = Duration::from_secs(2);
                            c
                        }
                        Err(err) => {
                            notifier.log_warn(&format!(
                                "Unity error logcat watcher unavailable: {}",
                                err
                            ));
                            std::thread::sleep(backoff);
                            backoff = (backoff * 2).min(Duration::from_secs(30));
                            continue;
                        }
                    };

                    if let Some(stdout) = child.stdout.take() {
                        let reader = BufReader::new(stdout);
                        for line_res in reader.lines() {
                            if stop_reader.load(Ordering::Relaxed) {
                                break;
                            }
                            match line_res {
                                Ok(raw) => {
                                    if tx.send(raw).is_err() {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    if stop_reader.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                }
            });

        let flush_idle = Duration::from_millis(450);
        let mut batcher = UnityErrorBatcher::new();
        let mut tick = tokio::time::interval(Duration::from_millis(250));

        loop {
            tokio::select! {
                _ = shutdown.notified() => {
                    stop_flag.store(true, Ordering::Relaxed);
                    if let Some((tag, summary, body)) = batcher.flush(Instant::now()) {
                        let _ = record_and_forward_unity_error(&state, tag, summary, body).await;
                    }
                    return;
                }
                maybe_line = rx.recv() => {
                    match maybe_line {
                        Some(raw) => {
                            if let Some((tag, summary, body)) = batcher.push_raw_line(&raw, Instant::now()) {
                                let _ = record_and_forward_unity_error(&state, tag, summary, body).await;
                            }
                        }
                        None => {
                            if let Some((tag, summary, body)) = batcher.flush(Instant::now()) {
                                let _ = record_and_forward_unity_error(&state, tag, summary, body).await;
                            }
                            return;
                        }
                    }
                }
                _ = tick.tick() => {
                    if let Some(last) = batcher.last_line_at()
                        && last.elapsed() >= flush_idle
                        && let Some((tag, summary, body)) = batcher.flush(Instant::now())
                    {
                        let _ = record_and_forward_unity_error(&state, tag, summary, body).await;
                    }
                }
            }
        }
    })
}

#[cfg(not(target_os = "android"))]
pub fn spawn_unity_error_collector(
    _state: Arc<BridgeState>,
    _shutdown: Arc<Notify>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_coalesces_and_deduplicates_unity_exceptions() {
        let mut batcher = UnityErrorBatcher::new();
        let t0 = Instant::now();

        // Bridge's own log tag must be ignored to prevent feedback loops.
        assert!(
            batcher
                .push_raw_line("12-02 22:15:00.001 E/IdolFestiveBridge(1234): ignore me", t0)
                .is_none()
        );
        assert!(!batcher.has_pending());

        // Multi-line Unity C# exception coalesces into one report.
        assert!(
            batcher
                .push_raw_line(
                    "12-02 22:15:01.100 E/Unity   (1234): KeyNotFoundException: The given key '101' was not present in the dictionary.",
                    t0
                )
                .is_none()
        );
        assert!(
            batcher
                .push_raw_line(
                    "12-02 22:15:01.101 E/Unity   (1234):   at KLab.PresentBox.RenderItem (System.Int32 id) [0x00042] in <abc>:0",
                    t0
                )
                .is_none()
        );
        assert!(
            batcher
                .push_raw_line(
                    "12-02 22:15:01.102 E/Unity   (1234): (Filename: ./Runtime/Export/Debug/Debug.bindings.h Line: 39)",
                    t0
                )
                .is_none()
        );
        let (tag, summary, body) = batcher.flush(t0 + Duration::from_secs(1)).unwrap();
        assert_eq!(tag, "Unity");
        assert!(summary.contains("KeyNotFoundException"));
        assert!(body.contains("KLab.PresentBox.RenderItem"));

        // Duplicate within cooldown window is suppressed.
        let _ = batcher.push_raw_line(
            "12-02 22:15:05.000 E/Unity   (1234): KeyNotFoundException: The given key '101' was not present in the dictionary.",
            t0 + Duration::from_secs(5),
        );
        assert!(batcher.flush(t0 + Duration::from_secs(6)).is_none());

        // Threadtime format also parses cleanly.
        let parsed = parse_logcat_line(
            "12-02 22:16:00.200 1234 1255 E Unity   : NullReferenceException: Object reference not set",
        )
        .unwrap();
        assert_eq!(parsed.level, 'E');
        assert_eq!(parsed.tag, "Unity");
        assert!(parsed.message.starts_with("NullReferenceException"));
    }
}
