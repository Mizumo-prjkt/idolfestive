use anyhow::{Context, Result, bail};
use chrono::Utc;
use idolfestive_core::{RegionInitMode, ResolvedPaths};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::Path;
use tracing::info;

const STREAM_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFileEntry {
    pub name: String,
    pub size_bytes: u64,
    pub sha1_hex: String,
    pub is_sqlite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub snapshot_id: String,
    pub label: Option<String>,
    pub created_at_utc: String,
    pub region_init_mode: RegionInitMode,
    pub total_bytes: u64,
    pub files: Vec<BackupFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupVerification {
    pub snapshot_id: String,
    pub valid: bool,
    pub checked_files: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreReport {
    pub restored_snapshot_id: String,
    pub safety_backup_id: String,
    pub restored_files: Vec<String>,
}

fn sanitize_label(label: &str) -> String {
    let cleaned: String = label
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    cleaned.trim_matches('_').to_string()
}

fn validate_snapshot_id(snapshot_id: &str) -> Result<()> {
    if snapshot_id.is_empty()
        || snapshot_id.contains('/')
        || snapshot_id.contains('\\')
        || snapshot_id.contains("..")
        || !snapshot_id.starts_with("snap_")
    {
        bail!("invalid snapshot identifier '{}'", snapshot_id);
    }
    Ok(())
}

fn sha1_file(path: &Path) -> Result<(String, u64)> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut reader = BufReader::with_capacity(STREAM_CHUNK, file);
    let mut hasher = Sha1::new();
    let mut buf = [0u8; STREAM_CHUNK];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex::encode(hasher.finalize()), total))
}

/// Produces a WAL-safe, crash-consistent standalone SQLite snapshot using `VACUUM INTO`.
fn snapshot_sqlite_file(src: &Path, dst: &Path) -> Result<()> {
    if dst.exists() {
        fs::remove_file(dst)?;
    }
    let conn = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("failed to open SQLite source {}", src.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let dst_str = dst
        .to_str()
        .context("backup target path is not valid UTF-8")?;
    conn.execute("VACUUM INTO ?1", [dst_str])
        .with_context(|| format!("SQLite VACUUM INTO failed for {}", src.display()))?;
    Ok(())
}

pub fn create_workspace_backup(
    paths: &ResolvedPaths,
    label: Option<&str>,
    region_init_mode: RegionInitMode,
) -> Result<BackupManifest> {
    fs::create_dir_all(&paths.backup_dir)?;

    let now = Utc::now();
    let clean_label = label.map(sanitize_label).filter(|s| !s.is_empty());
    let base_id = match &clean_label {
        Some(lbl) => format!("snap_{}_{}", now.format("%Y%m%d_%H%M%S"), lbl),
        None => format!("snap_{}", now.format("%Y%m%d_%H%M%S")),
    };

    // Ensure unique directory even if two snapshots are triggered within the same second.
    let mut snapshot_id = base_id.clone();
    let mut suffix = 1u32;
    while paths.backup_dir.join(&snapshot_id).exists() {
        snapshot_id = format!("{}_{}", base_id, suffix);
        suffix += 1;
    }

    let tmp_dir = paths.backup_dir.join(format!(".tmp_{}", snapshot_id));
    let final_dir = paths.backup_dir.join(&snapshot_id);
    if tmp_dir.exists() {
        fs::remove_dir_all(&tmp_dir)?;
    }
    fs::create_dir_all(&tmp_dir)?;

    let result: Result<BackupManifest> = (|| {
        let mut files = Vec::new();
        let mut total_bytes = 0u64;

        let sqlite_sources: [(&str, &Path); 4] = [
            ("userdata.db", &paths.userdata_db),
            ("serverstate.db", &paths.serverstate_db),
            ("serverdata.db", &paths.serverdata_db),
            ("daily_theater_custom.db", &paths.daily_theater_custom_db),
        ];
        for (name, src) in sqlite_sources {
            if !src.exists() {
                continue;
            }
            let dst = tmp_dir.join(name);
            snapshot_sqlite_file(src, &dst)?;
            let (sha1_hex, size_bytes) = sha1_file(&dst)?;
            total_bytes = total_bytes.saturating_add(size_bytes);
            files.push(BackupFileEntry {
                name: name.to_string(),
                size_bytes,
                sha1_hex,
                is_sqlite: true,
            });
        }

        if paths.config_json.exists() {
            let dst = tmp_dir.join("config.json");
            fs::copy(&paths.config_json, &dst)?;
            let (sha1_hex, size_bytes) = sha1_file(&dst)?;
            total_bytes = total_bytes.saturating_add(size_bytes);
            files.push(BackupFileEntry {
                name: "config.json".to_string(),
                size_bytes,
                sha1_hex,
                is_sqlite: false,
            });
        }

        let manifest = BackupManifest {
            snapshot_id: snapshot_id.clone(),
            label: clean_label,
            created_at_utc: now.to_rfc3339(),
            region_init_mode,
            total_bytes,
            files,
        };
        let raw_manifest = serde_json::to_string_pretty(&manifest)?;
        fs::write(tmp_dir.join("manifest.json"), raw_manifest)?;
        Ok(manifest)
    })();

    match result {
        Ok(manifest) => {
            fs::rename(&tmp_dir, &final_dir)?;
            info!(
                snapshot_id = %manifest.snapshot_id,
                files = manifest.files.len(),
                total_bytes = manifest.total_bytes,
                "Created atomic workspace backup snapshot"
            );
            Ok(manifest)
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            Err(err)
        }
    }
}

pub fn list_workspace_backups(backup_dir: &Path) -> Result<Vec<BackupManifest>> {
    if !backup_dir.exists() {
        return Ok(Vec::new());
    }
    let mut manifests = Vec::new();
    for entry in fs::read_dir(backup_dir)?.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("manifest.json");
        if !manifest_path.exists() {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&manifest_path)
            && let Ok(manifest) = serde_json::from_str::<BackupManifest>(&raw)
        {
            manifests.push(manifest);
        }
    }
    manifests.sort_by(|a, b| b.created_at_utc.cmp(&a.created_at_utc));
    Ok(manifests)
}

pub fn verify_workspace_backup(backup_dir: &Path, snapshot_id: &str) -> Result<BackupVerification> {
    validate_snapshot_id(snapshot_id)?;
    let snap_dir = backup_dir.join(snapshot_id);
    let manifest_path = snap_dir.join("manifest.json");
    let raw = fs::read_to_string(&manifest_path)
        .with_context(|| format!("missing manifest in {}", snap_dir.display()))?;
    let manifest: BackupManifest = serde_json::from_str(&raw)?;

    let mut errors = Vec::new();
    if manifest.snapshot_id != snapshot_id || manifest.files.is_empty() {
        errors.push("Snapshot ID mismatch or empty manifest".to_string());
    }
    for entry in &manifest.files {
        if !matches!(
            entry.name.as_str(),
            "userdata.db"
                | "serverstate.db"
                | "serverdata.db"
                | "daily_theater_custom.db"
                | "config.json"
        ) {
            errors.push(format!("unknown snapshot file {}", entry.name));
            continue;
        }
        let fpath = snap_dir.join(&entry.name);
        if !fpath.exists() {
            errors.push(format!("missing file {}", entry.name));
            continue;
        }
        match sha1_file(&fpath) {
            Ok((sha, size)) => {
                if size != entry.size_bytes {
                    errors.push(format!(
                        "{}: size mismatch (expected {}, got {})",
                        entry.name, entry.size_bytes, size
                    ));
                }
                if sha != entry.sha1_hex {
                    errors.push(format!(
                        "{}: SHA-1 mismatch (expected {}, got {})",
                        entry.name, entry.sha1_hex, sha
                    ));
                }
            }
            Err(e) => errors.push(format!("{}: read error {}", entry.name, e)),
        }
    }

    Ok(BackupVerification {
        snapshot_id: snapshot_id.to_string(),
        valid: errors.is_empty(),
        checked_files: manifest.files.len(),
        errors,
    })
}

fn restore_sqlite_file(src: &Path, dst: &Path) -> Result<()> {
    // Open server connections must keep using the same database inode and WAL.
    let source = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut target = Connection::open(dst)?;
    let backup = rusqlite::backup::Backup::new(&source, &mut target)?;
    if !matches!(backup.step(-1)?, rusqlite::backup::StepResult::Done) {
        bail!(
            "Database {} is busy. Retry when players are offline.",
            dst.display()
        );
    }
    Ok(())
}

pub fn restore_workspace_backup(paths: &ResolvedPaths, snapshot_id: &str) -> Result<RestoreReport> {
    validate_snapshot_id(snapshot_id)?;
    let verify = verify_workspace_backup(&paths.backup_dir, snapshot_id)?;
    if !verify.valid {
        bail!(
            "refusing to restore corrupted snapshot {}: {}",
            snapshot_id,
            verify.errors.join("; ")
        );
    }

    // Take an automatic safety snapshot before overwriting live workspace state.
    let safety = create_workspace_backup(paths, Some("pre_restore"), RegionInitMode::All)?;
    let snap_dir = paths.backup_dir.join(snapshot_id);
    let manifest: BackupManifest =
        serde_json::from_str(&fs::read_to_string(snap_dir.join("manifest.json"))?)?;

    let mut restored_files = Vec::new();
    for entry in &manifest.files {
        let src = snap_dir.join(&entry.name);
        let dst = match entry.name.as_str() {
            "userdata.db" => paths.userdata_db.clone(),
            "serverstate.db" => paths.serverstate_db.clone(),
            "serverdata.db" => paths.serverdata_db.clone(),
            "daily_theater_custom.db" => paths.daily_theater_custom_db.clone(),
            "config.json" => paths.workspace_root.join("config.json"),
            _ => continue,
        };
        if entry.name == "config.json" {
            let tmp = dst.with_extension("restore.tmp");
            fs::copy(&src, &tmp)?;
            fs::rename(&tmp, &dst)?;
        } else {
            restore_sqlite_file(&src, &dst).with_context(|| {
                format!(
                    "Failed to restore {}. Safety snapshot: {}",
                    entry.name, safety.snapshot_id
                )
            })?;
        }
        restored_files.push(entry.name.clone());
    }

    Ok(RestoreReport {
        restored_snapshot_id: snapshot_id.to_string(),
        safety_backup_id: safety.snapshot_id,
        restored_files,
    })
}

pub fn delete_workspace_backup(backup_dir: &Path, snapshot_id: &str) -> Result<()> {
    validate_snapshot_id(snapshot_id)?;
    let snap_dir = backup_dir.join(snapshot_id);
    if !snap_dir.exists() {
        bail!("snapshot '{}' does not exist", snapshot_id);
    }
    fs::remove_dir_all(&snap_dir)
        .with_context(|| format!("failed to remove snapshot {}", snap_dir.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UserDataStore;
    use idolfestive_core::DataSourceMode;
    use std::path::PathBuf;

    #[test]
    fn creates_verifies_and_restores_real_sqlite_snapshot() {
        let Some(ref_root) = std::env::var_os("IDOLFESTIVE_TEST_DATA_ROOT").map(PathBuf::from) else {
            return;
        };
        if !ref_root.exists() {
            return;
        }
        let temp_ws =
            std::env::temp_dir().join(format!("idolfestive_backup_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_ws);
        fs::create_dir_all(&temp_ws).unwrap();

        let paths =
            ResolvedPaths::resolve(&temp_ws, Some(&ref_root), DataSourceMode::SymlinkRef).unwrap();
        let store = UserDataStore::open(&paths.userdata_db).unwrap();
        assert_eq!(store.user_count().unwrap(), 0);
        store
            .set_kv(0, "test", "state", &serde_json::json!(1))
            .unwrap();

        let manifest =
            create_workspace_backup(&paths, Some("unit-test"), RegionInitMode::EnOnly).unwrap();
        assert_eq!(manifest.region_init_mode, RegionInitMode::EnOnly);
        assert!(manifest.files.iter().any(|f| f.name == "userdata.db"));

        let listed = list_workspace_backups(&paths.backup_dir).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].snapshot_id, manifest.snapshot_id);

        let verification =
            verify_workspace_backup(&paths.backup_dir, &manifest.snapshot_id).unwrap();
        assert!(verification.valid);

        store
            .set_kv(0, "test", "state", &serde_json::json!(2))
            .unwrap();
        let restore = restore_workspace_backup(&paths, &manifest.snapshot_id).unwrap();
        assert_eq!(
            store.get_kv(0, "test", "state").unwrap(),
            Some(serde_json::json!(1))
        );
        assert!(
            verify_workspace_backup(&paths.backup_dir, &restore.safety_backup_id)
                .unwrap()
                .valid
        );
        drop(store);
        assert_eq!(restore.restored_snapshot_id, manifest.snapshot_id);
        assert!(restore.restored_files.iter().any(|n| n == "userdata.db"));

        delete_workspace_backup(&paths.backup_dir, &manifest.snapshot_id).unwrap();
        let _ = fs::remove_dir_all(&temp_ws);
    }
}
