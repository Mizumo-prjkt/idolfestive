use anyhow::Result;
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::store::UserDataStore;

/// Synthetic `caution_id` offset reserved for server-wide first-login `CautionOnly` notices.
pub const SERVER_NOTICE_CAUTION_ID_BASE: i64 = 900_000_000_000;

/// Default maximum bytes read when rendering an interactive crash payload preview.
pub const DEFAULT_CRASH_PREVIEW_MAX_BYTES: usize = 64 * 1024;

/// Maximum bytes rendered in the formatted hex dump view.
pub const DEFAULT_CRASH_HEX_MAX_BYTES: usize = 2048;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashReportRecord {
    pub id: i64,
    pub received_at: i64,
    pub source: String,
    pub client_ip: String,
    pub app_id: String,
    pub content_type: String,
    pub payload_size: i64,
    pub summary: String,
    pub body_preview: String,
    pub file_path: String,
}

#[derive(Debug, Clone, Default)]
pub struct CrashPayloadInspection {
    pub file_exists: bool,
    pub file_size: u64,
    pub preview_bytes_read: usize,
    pub truncated: bool,
    pub is_mostly_text: bool,
    pub text_preview: String,
    pub hex_preview: String,
}

/// Resolves a stored relative crash payload path strictly inside `<workspace_root>/crashes/`.
/// Rejects absolute paths, parent traversal (`..`), paths outside `crashes/`, and symlinks escaping `crashes/`.
pub fn resolve_safe_crash_payload_path(workspace_root: &Path, rel_path: &str) -> Option<PathBuf> {
    let trimmed = rel_path.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return None;
    }
    let rel = Path::new(&trimmed);
    if rel.is_absolute() {
        return None;
    }
    let mut normals = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => normals.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    // Must be `crashes/<filename>` (single file directly inside `crashes/`).
    if normals.len() != 2 || normals[0] != "crashes" {
        return None;
    }
    let crash_dir = workspace_root.join("crashes");
    let canonical_dir = fs::canonicalize(&crash_dir).ok()?;
    let candidate = canonical_dir.join(normals[1]);
    let canonical_file = fs::canonicalize(&candidate).ok()?;
    if !canonical_file.starts_with(&canonical_dir) || !canonical_file.is_file() {
        return None;
    }
    Some(canonical_file)
}

pub fn format_hex_dump(bytes: &[u8], max_bytes: usize) -> String {
    let slice = &bytes[..bytes.len().min(max_bytes)];
    let mut out = String::new();
    for (row_idx, chunk) in slice.chunks(16).enumerate() {
        let offset = row_idx * 16;
        out.push_str(&format!("{offset:08x}  "));
        for i in 0..16 {
            if i == 8 {
                out.push(' ');
            }
            if let Some(b) = chunk.get(i) {
                out.push_str(&format!("{b:02x} "));
            } else {
                out.push_str("   ");
            }
        }
        out.push_str(" |");
        for b in chunk {
            if (0x20..=0x7e).contains(b) {
                out.push(*b as char);
            } else {
                out.push('.');
            }
        }
        out.push_str("|\n");
    }
    if bytes.len() > max_bytes {
        out.push_str(&format!(
            "... ({} more bytes omitted from hex dump; download .bin for full raw payload)\n",
            bytes.len() - max_bytes
        ));
    }
    out
}

fn extract_readable_payload_text(bytes: &[u8]) -> (bool, String) {
    if bytes.is_empty() {
        return (true, String::new());
    }
    let has_nul = bytes.contains(&0);
    let printable_bytes = bytes
        .iter()
        .filter(|&&b| (0x20..=0x7e).contains(&b) || b == b'\n' || b == b'\r' || b == b'\t')
        .count();
    let is_mostly_text = !has_nul && printable_bytes * 100 >= bytes.len() * 85;
    if is_mostly_text {
        let lossy = String::from_utf8_lossy(bytes);
        let cleaned: String = lossy
            .chars()
            .filter(|&c| !c.is_control() || c == '\n' || c == '\r' || c == '\t')
            .collect();
        return (true, cleaned.replace("\r\n", "\n"));
    }

    // Binary payload (e.g., minidump, protobuf, gzip, multipart): extract printable ASCII runs (>= 4 chars)
    // so exception names, stack symbols, and headers are readable immediately.
    let mut runs = Vec::new();
    let mut current = String::new();
    for &b in bytes {
        if (0x20..=0x7e).contains(&b) || b == b'\t' {
            current.push(b as char);
        } else {
            if current.trim().len() >= 4 {
                runs.push(current.trim().to_string());
            }
            current.clear();
        }
    }
    if current.trim().len() >= 4 {
        runs.push(current.trim().to_string());
    }
    let extracted = if runs.is_empty() {
        String::new()
    } else {
        runs.join("\n")
    };
    (false, extracted)
}

/// Reads and formats a stored crash payload `.bin` file (or falls back to DB `body_preview` if the file is missing).
pub fn inspect_crash_payload(
    workspace_root: &Path,
    report: &CrashReportRecord,
    max_read_bytes: usize,
) -> CrashPayloadInspection {
    let cap = max_read_bytes.clamp(512, 512 * 1024);
    if let Some(full_path) = resolve_safe_crash_payload_path(workspace_root, &report.file_path)
        && let Ok(meta) = fs::metadata(&full_path)
        && let Ok(mut f) = File::open(&full_path)
    {
        let file_size = meta.len();
        let mut buf = Vec::with_capacity((file_size as usize).min(cap));
        let mut limited = (&mut f).take(cap as u64);
        if limited.read_to_end(&mut buf).is_ok() {
            let truncated = file_size > buf.len() as u64;
            let (is_mostly_text, mut text_preview) = extract_readable_payload_text(&buf);
            if text_preview.trim().is_empty() && !report.body_preview.trim().is_empty() {
                text_preview = report.body_preview.clone();
            }
            let hex_preview = format_hex_dump(&buf, DEFAULT_CRASH_HEX_MAX_BYTES);
            return CrashPayloadInspection {
                file_exists: true,
                file_size,
                preview_bytes_read: buf.len(),
                truncated,
                is_mostly_text,
                text_preview,
                hex_preview,
            };
        }
    }

    let fallback_text = if !report.body_preview.trim().is_empty() {
        report.body_preview.clone()
    } else {
        report.summary.clone()
    };
    let preview_bytes_read = fallback_text.len();
    let hex_preview = if fallback_text.is_empty() {
        String::new()
    } else {
        format_hex_dump(fallback_text.as_bytes(), DEFAULT_CRASH_HEX_MAX_BYTES)
    };
    CrashPayloadInspection {
        file_exists: false,
        file_size: report.payload_size.max(0) as u64,
        preview_bytes_read,
        truncated: false,
        is_mostly_text: true,
        text_preview: fallback_text,
        hex_preview,
    }
}

impl UserDataStore {
    #[allow(clippy::too_many_arguments)]
    pub fn record_crash_report(
        &self,
        source: &str,
        client_ip: &str,
        app_id: &str,
        content_type: &str,
        payload_size: i64,
        summary: &str,
        body_preview: &str,
        file_path: &str,
    ) -> Result<i64> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_crash_reports \
             (received_at, source, client_ip, app_id, content_type, payload_size, summary, body_preview, file_path) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                now,
                source.trim(),
                client_ip.trim(),
                app_id.trim(),
                content_type.trim(),
                payload_size.max(0),
                summary.trim(),
                body_preview,
                file_path.trim()
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_crash_reports(&self, limit: i64) -> Result<Vec<CrashReportRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, received_at, source, client_ip, app_id, content_type, payload_size, \
                    summary, body_preview, file_path \
             FROM u_crash_reports ORDER BY id DESC LIMIT ?1",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map([limit], |r| {
            Ok(CrashReportRecord {
                id: r.get(0)?,
                received_at: r.get(1)?,
                source: r.get(2)?,
                client_ip: r.get(3)?,
                app_id: r.get(4)?,
                content_type: r.get(5)?,
                payload_size: r.get(6)?,
                summary: r.get(7)?,
                body_preview: r.get(8)?,
                file_path: r.get(9)?,
            })
        })? {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_crash_report(&self, id: i64) -> Result<Option<CrashReportRecord>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT id, received_at, source, client_ip, app_id, content_type, payload_size, \
                        summary, body_preview, file_path \
                 FROM u_crash_reports WHERE id = ?1",
                [id],
                |r| {
                    Ok(CrashReportRecord {
                        id: r.get(0)?,
                        received_at: r.get(1)?,
                        source: r.get(2)?,
                        client_ip: r.get(3)?,
                        app_id: r.get(4)?,
                        content_type: r.get(5)?,
                        payload_size: r.get(6)?,
                        summary: r.get(7)?,
                        body_preview: r.get(8)?,
                        file_path: r.get(9)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Deletes a single crash report row by ID and returns its stored `file_path` (if any) when deleted.
    pub fn delete_crash_report(&self, id: i64) -> Result<Option<String>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let path: Option<String> = tx
            .query_row(
                "SELECT file_path FROM u_crash_reports WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(file_path) = path else {
            return Ok(None);
        };
        tx.execute("DELETE FROM u_crash_reports WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(Some(file_path))
    }

    pub fn crash_report_count(&self) -> Result<i64> {
        let conn = self.conn.lock();
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM u_crash_reports", [], |r| r.get(0))?;
        Ok(count)
    }

    /// Removes crash report rows older than `retention_days` and returns any deleted payload paths.
    pub fn prune_old_crash_reports(&self, retention_days: i32) -> Result<Vec<String>> {
        let days = retention_days.clamp(1, 365) as i64;
        let cutoff = Utc::now().timestamp() - days * 86_400;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut paths = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT file_path FROM u_crash_reports WHERE received_at < ?1 AND file_path != ''",
            )?;
            for row in stmt.query_map([cutoff], |r| r.get::<_, String>(0))? {
                paths.push(row?);
            }
        }
        tx.execute(
            "DELETE FROM u_crash_reports WHERE received_at < ?1",
            [cutoff],
        )?;
        tx.commit()?;
        Ok(paths)
    }

    /// Deletes all crash report rows and returns any stored payload paths so callers can clean disk files.
    pub fn purge_all_crash_reports(&self) -> Result<(usize, Vec<String>)> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut paths = Vec::new();
        {
            let mut stmt =
                tx.prepare("SELECT file_path FROM u_crash_reports WHERE file_path != ''")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                paths.push(row?);
            }
        }
        let deleted = tx.execute("DELETE FROM u_crash_reports", [])?;
        tx.commit()?;
        Ok((deleted, paths))
    }

    pub fn has_acknowledged_server_notice(
        &self,
        user_id: i32,
        notice_version: i32,
    ) -> Result<bool> {
        let conn = self.conn.lock();
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM u_server_notice_ack WHERE user_id = ?1 AND notice_version = ?2)",
            params![user_id, notice_version],
            |r| r.get(0),
        )?;
        Ok(exists)
    }

    pub fn acknowledge_server_notice(&self, user_id: i32, notice_version: i32) -> Result<()> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO u_server_notice_ack (user_id, notice_version, acknowledged_at) \
             VALUES (?1, ?2, ?3)",
            params![user_id, notice_version, now],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn crash_reports_and_server_notice_acks_roundtrip() {
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory db");

        let id = store
            .record_crash_report(
                "crashlytics_report",
                "127.0.0.1",
                "com.klab.lovelive.allstars.global",
                "application/octet-stream",
                2048,
                "NullReferenceException in LiveScene",
                "stack trace preview",
                "crashes/test_1.bin",
            )
            .expect("record crash");
        assert!(id > 0);
        assert_eq!(store.crash_report_count().unwrap(), 1);
        let list = store.list_crash_reports(10).unwrap();
        assert_eq!(list[0].source, "crashlytics_report");

        let (deleted, paths) = store.purge_all_crash_reports().unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(paths, vec!["crashes/test_1.bin".to_string()]);
        assert_eq!(store.crash_report_count().unwrap(), 0);

        assert!(!store.has_acknowledged_server_notice(42, 1).unwrap());
        store.acknowledge_server_notice(42, 1).unwrap();
        assert!(store.has_acknowledged_server_notice(42, 1).unwrap());
        assert!(!store.has_acknowledged_server_notice(42, 2).unwrap());
    }

    #[test]
    fn crash_report_get_delete_and_payload_inspection_enforce_crashes_boundary() {
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory db");
        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_crash_inspect_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let crash_dir = tmp.join("crashes");
        fs::create_dir_all(&crash_dir).unwrap();
        let text_file = crash_dir.join("sample_text.bin");
        fs::write(
            &text_file,
            b"NullReferenceException: at LiveScene.Update()\nLine 2",
        )
        .unwrap();
        let bin_file = crash_dir.join("sample_bin.bin");
        fs::write(
            &bin_file,
            b"\x00\x01\x02\x7fELF\x00CrashlyticsSymbol\x00\xff\xfe",
        )
        .unwrap();
        let outside_file = tmp.join("secret.txt");
        fs::write(&outside_file, b"do not read").unwrap();

        assert!(resolve_safe_crash_payload_path(&tmp, "crashes/sample_text.bin").is_some());
        assert!(resolve_safe_crash_payload_path(&tmp, "../secret.txt").is_none());
        assert!(resolve_safe_crash_payload_path(&tmp, "crashes/../secret.txt").is_none());
        assert!(resolve_safe_crash_payload_path(&tmp, "secret.txt").is_none());
        assert!(resolve_safe_crash_payload_path(&tmp, "/etc/passwd").is_none());

        let id1 = store
            .record_crash_report(
                "smartbeat_error",
                "192.168.1.50",
                "smartbeat",
                "text/plain",
                52,
                "NullReferenceException",
                "preview1",
                "crashes/sample_text.bin",
            )
            .unwrap();
        let id2 = store
            .record_crash_report(
                "crashlytics_minidump",
                "192.168.1.51",
                "com.klab.lovelive.allstars",
                "application/octet-stream",
                29,
                "Binary minidump",
                "fallback preview",
                "crashes/sample_bin.bin",
            )
            .unwrap();

        let rec1 = store.get_crash_report(id1).unwrap().unwrap();
        let insp1 = inspect_crash_payload(&tmp, &rec1, 4096);
        assert!(insp1.file_exists);
        assert!(insp1.is_mostly_text);
        assert!(insp1.text_preview.contains("LiveScene.Update()"));
        assert!(insp1.hex_preview.contains("00000000"));

        let rec2 = store.get_crash_report(id2).unwrap().unwrap();
        let insp2 = inspect_crash_payload(&tmp, &rec2, 4096);
        assert!(insp2.file_exists);
        assert!(!insp2.is_mostly_text);
        assert!(insp2.text_preview.contains("CrashlyticsSymbol"));

        let deleted_path = store.delete_crash_report(id1).unwrap();
        assert_eq!(deleted_path.as_deref(), Some("crashes/sample_text.bin"));
        assert!(store.get_crash_report(id1).unwrap().is_none());
        assert!(store.delete_crash_report(id1).unwrap().is_none());

        let _ = fs::remove_dir_all(&tmp);
    }
}
