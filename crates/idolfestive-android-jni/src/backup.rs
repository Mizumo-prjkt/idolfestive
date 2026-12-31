use anyhow::{Context, Result, bail};
use chrono::Utc;
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const ZIP_LFH_SIG: u32 = 0x0403_4b50;
const ZIP_CDH_SIG: u32 = 0x0201_4b50;
const ZIP_EOCD_SIG: u32 = 0x0605_4b50;
const MANIFEST_ENTRY_NAME: &str = "idolfestive_user_backup_manifest.json";

/// Allowlist of user-owned / server-generated files eligible for compliance-safe backups.
/// Copyrighted encrypted game assets (.tar, assets/db/, static/, serverdata.db, APKs) are
/// strictly excluded and never packed or restored.
const ALLOWED_SQLITE_DBS: &[&str] = &[
    "userdata.db",
    "serverstate.db",
    "daily_theater_custom.db",
];
const ALLOWED_CONFIG_FILES: &[&str] = &["config.json"];
const ALLOWED_KEY_FILES: &[&str] = &["privatekey.pem", "publickey.pem"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBackupEntry {
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBackupManifest {
    pub format_version: u32,
    pub created_at_utc: String,
    pub excludes_copyrighted_assets: bool,
    pub includes_rsa_keys: bool,
    pub files: Vec<UserBackupEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBackupCreateReport {
    pub archive_path: String,
    pub archive_size_bytes: u64,
    pub files_included: Vec<String>,
    pub excludes_copyrighted_assets: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBackupRestoreReport {
    pub restored_files: Vec<String>,
    pub skipped_files: Vec<String>,
}

fn is_allowed_backup_file(name: &str, allow_rsa_keys: bool) -> bool {
    if ALLOWED_SQLITE_DBS.contains(&name) || ALLOWED_CONFIG_FILES.contains(&name) {
        return true;
    }
    if allow_rsa_keys && ALLOWED_KEY_FILES.contains(&name) {
        return true;
    }
    false
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

/// Safely snapshots a SQLite database (including live WAL changes) via `VACUUM INTO`.
fn snapshot_sqlite_bytes(db_path: &Path) -> Result<Vec<u8>> {
    let tmp = std::env::temp_dir().join(format!(
        "idolfestive_bak_{}_{}.sqlite",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = fs::remove_file(&tmp);
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("failed opening SQLite DB {}", db_path.display()))?;
    let escaped = tmp.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{}';", escaped))
        .with_context(|| format!("VACUUM INTO failed for {}", db_path.display()))?;
    drop(conn);
    let bytes = fs::read(&tmp)?;
    let _ = fs::remove_file(&tmp);
    Ok(bytes)
}

/// Creates a compliance-safe user backup ZIP containing ONLY user-owned runtime state
/// (`userdata.db`, `serverstate.db`, `daily_theater_custom.db`, `config.json`, and
/// optionally user-generated RSA keys). Encrypted game assets are strictly excluded.
pub fn create_user_backup(
    workspace_root: &Path,
    output_zip: &Path,
    include_rsa_keys: bool,
) -> Result<UserBackupCreateReport> {
    let mut payload_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut manifest_files: Vec<UserBackupEntry> = Vec::new();

    for db_name in ALLOWED_SQLITE_DBS {
        let p = workspace_root.join(db_name);
        if p.is_file() {
            let bytes = snapshot_sqlite_bytes(&p)?;
            manifest_files.push(UserBackupEntry {
                name: (*db_name).to_string(),
                size_bytes: bytes.len() as u64,
                sha256: sha256_bytes(&bytes),
            });
            payload_entries.push(((*db_name).to_string(), bytes));
        }
    }

    for cfg_name in ALLOWED_CONFIG_FILES {
        let p = workspace_root.join(cfg_name);
        if p.is_file() {
            let bytes = fs::read(&p)?;
            manifest_files.push(UserBackupEntry {
                name: (*cfg_name).to_string(),
                size_bytes: bytes.len() as u64,
                sha256: sha256_bytes(&bytes),
            });
            payload_entries.push(((*cfg_name).to_string(), bytes));
        }
    }

    if include_rsa_keys {
        for key_name in ALLOWED_KEY_FILES {
            let p = workspace_root.join(key_name);
            if p.is_file() {
                let bytes = fs::read(&p)?;
                manifest_files.push(UserBackupEntry {
                    name: (*key_name).to_string(),
                    size_bytes: bytes.len() as u64,
                    sha256: sha256_bytes(&bytes),
                });
                payload_entries.push(((*key_name).to_string(), bytes));
            }
        }
    }

    if payload_entries.is_empty() {
        bail!(
            "no user state files found in {} to back up",
            workspace_root.display()
        );
    }

    let manifest = UserBackupManifest {
        format_version: 1,
        created_at_utc: Utc::now().to_rfc3339(),
        excludes_copyrighted_assets: true,
        includes_rsa_keys: include_rsa_keys,
        files: manifest_files.clone(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    payload_entries.insert(0, (MANIFEST_ENTRY_NAME.to_string(), manifest_bytes));

    if let Some(parent) = output_zip.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let tmp_zip = output_zip.with_extension("zip.tmp");
    write_deflated_zip(&tmp_zip, &payload_entries)?;
    fs::rename(&tmp_zip, output_zip)?;
    let archive_size_bytes = fs::metadata(output_zip)?.len();

    Ok(UserBackupCreateReport {
        archive_path: output_zip.display().to_string(),
        archive_size_bytes,
        files_included: manifest_files.into_iter().map(|f| f.name).collect(),
        excludes_copyrighted_assets: true,
    })
}

/// Verifies and restores a compliance-safe user backup ZIP into `workspace_root`.
/// Rejects any archive entry outside the user-state allowlist or failing SHA-256 verification.
pub fn restore_user_backup(
    workspace_root: &Path,
    archive_path: &Path,
    restore_rsa_keys: bool,
) -> Result<UserBackupRestoreReport> {
    let entries = read_zip_entries(archive_path)?;
    let manifest_bytes = entries
        .get(MANIFEST_ENTRY_NAME)
        .context("backup archive missing idolfestive_user_backup_manifest.json")?;
    let manifest: UserBackupManifest =
        serde_json::from_slice(manifest_bytes).context("invalid backup manifest JSON")?;
    if !manifest.excludes_copyrighted_assets {
        bail!("backup manifest did not declare excludes_copyrighted_assets=true");
    }

    // Strict verification pass before touching workspace_root.
    for entry in &manifest.files {
        if entry.name.contains('/') || entry.name.contains('\\') || entry.name.contains("..") {
            bail!("unsafe path '{}' in backup manifest", entry.name);
        }
        if !is_allowed_backup_file(&entry.name, true) {
            bail!(
                "refusing non-user-state file '{}' inside backup archive",
                entry.name
            );
        }
        let data = entries
            .get(&entry.name)
            .with_context(|| format!("archive missing declared file '{}'", entry.name))?;
        let actual_sha = sha256_bytes(data);
        if actual_sha != entry.sha256 {
            bail!(
                "SHA-256 mismatch for '{}' (expected {}, got {})",
                entry.name,
                entry.sha256,
                actual_sha
            );
        }
    }

    fs::create_dir_all(workspace_root)?;
    let mut restored_files = Vec::new();
    let mut skipped_files = Vec::new();

    for entry in &manifest.files {
        if !is_allowed_backup_file(&entry.name, restore_rsa_keys) {
            skipped_files.push(entry.name.clone());
            continue;
        }
        let data = &entries[&entry.name];
        let dest = workspace_root.join(&entry.name);
        let tmp = workspace_root.join(format!(".{}.restore.tmp", entry.name));
        fs::write(&tmp, data)?;
        fs::rename(&tmp, &dest)?;

        // Remove stale WAL/SHM sidecars when restoring SQLite databases.
        if ALLOWED_SQLITE_DBS.contains(&entry.name.as_str()) {
            let _ = fs::remove_file(PathBuf::from(format!("{}-wal", dest.display())));
            let _ = fs::remove_file(PathBuf::from(format!("{}-shm", dest.display())));
        }
        #[cfg(unix)]
        if entry.name == "privatekey.pem" {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o600));
        }

        restored_files.push(entry.name.clone());
    }

    Ok(UserBackupRestoreReport {
        restored_files,
        skipped_files,
    })
}

fn write_u16_le(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn write_u32_le(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn read_u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn write_deflated_zip(path: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    let mut f = File::create(path)?;
    let mut off = 0u64;
    let mut cd: Vec<(String, u32, u32, u32, u32)> = Vec::with_capacity(entries.len());

    for (name, plain) in entries {
        let crc = crc32fast::hash(plain);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(plain)?;
        let comp = enc.finish()?;
        let nb = name.as_bytes();
        let mut lfh = [0u8; 30];
        write_u32_le(&mut lfh, 0, ZIP_LFH_SIG);
        write_u16_le(&mut lfh, 4, 20);
        write_u16_le(&mut lfh, 8, 8);
        write_u32_le(&mut lfh, 14, crc);
        write_u32_le(&mut lfh, 18, comp.len() as u32);
        write_u32_le(&mut lfh, 22, plain.len() as u32);
        write_u16_le(&mut lfh, 26, nb.len() as u16);
        f.write_all(&lfh)?;
        f.write_all(nb)?;
        f.write_all(&comp)?;
        cd.push((
            name.clone(),
            crc,
            comp.len() as u32,
            plain.len() as u32,
            off as u32,
        ));
        off += 30 + nb.len() as u64 + comp.len() as u64;
    }

    let cd_start = off;
    for (name, crc, comp_len, uncomp_len, local_off) in &cd {
        let nb = name.as_bytes();
        let mut cdh = [0u8; 46];
        write_u32_le(&mut cdh, 0, ZIP_CDH_SIG);
        write_u16_le(&mut cdh, 4, 20);
        write_u16_le(&mut cdh, 6, 20);
        write_u16_le(&mut cdh, 10, 8);
        write_u32_le(&mut cdh, 16, *crc);
        write_u32_le(&mut cdh, 20, *comp_len);
        write_u32_le(&mut cdh, 24, *uncomp_len);
        write_u16_le(&mut cdh, 28, nb.len() as u16);
        write_u32_le(&mut cdh, 42, *local_off);
        f.write_all(&cdh)?;
        f.write_all(nb)?;
        off += 46 + nb.len() as u64;
    }

    let mut eocd = [0u8; 22];
    write_u32_le(&mut eocd, 0, ZIP_EOCD_SIG);
    write_u16_le(&mut eocd, 8, cd.len() as u16);
    write_u16_le(&mut eocd, 10, cd.len() as u16);
    write_u32_le(&mut eocd, 12, (off - cd_start) as u32);
    write_u32_le(&mut eocd, 16, cd_start as u32);
    f.write_all(&eocd)?;
    f.flush()?;
    Ok(())
}

fn read_zip_entries(path: &Path) -> Result<HashMap<String, Vec<u8>>> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    if len < 22 {
        bail!("invalid ZIP archive (too small)");
    }
    let tail_len = len.min(65557) as usize;
    f.seek(SeekFrom::Start(len - tail_len as u64))?;
    let mut tail = vec![0u8; tail_len];
    f.read_exact(&mut tail)?;

    let eocd_pos = (0..=tail_len - 22)
        .rev()
        .find(|&i| read_u32_le(&tail, i) == ZIP_EOCD_SIG)
        .context("ZIP EOCD signature not found")?;

    let entry_count = read_u16_le(&tail, eocd_pos + 10) as usize;
    let cd_size = read_u32_le(&tail, eocd_pos + 12) as usize;
    let cd_offset = read_u32_le(&tail, eocd_pos + 16) as u64;

    f.seek(SeekFrom::Start(cd_offset))?;
    let mut cd = vec![0u8; cd_size];
    f.read_exact(&mut cd)?;

    let mut out = HashMap::with_capacity(entry_count);
    let mut pos = 0usize;
    for _ in 0..entry_count {
        if pos + 46 > cd.len() || read_u32_le(&cd, pos) != ZIP_CDH_SIG {
            bail!("corrupt ZIP central directory");
        }
        let method = read_u16_le(&cd, pos + 10);
        let crc = read_u32_le(&cd, pos + 16);
        let comp_size = read_u32_le(&cd, pos + 20) as usize;
        let name_len = read_u16_le(&cd, pos + 28) as usize;
        let extra_len = read_u16_le(&cd, pos + 30) as usize;
        let comment_len = read_u16_le(&cd, pos + 32) as usize;
        let local_off = read_u32_le(&cd, pos + 42) as u64;
        let name = String::from_utf8(cd[pos + 46..pos + 46 + name_len].to_vec())?;
        pos += 46 + name_len + extra_len + comment_len;

        f.seek(SeekFrom::Start(local_off))?;
        let mut lfh = [0u8; 30];
        f.read_exact(&mut lfh)?;
        if read_u32_le(&lfh, 0) != ZIP_LFH_SIG {
            bail!("corrupt ZIP local file header for '{}'", name);
        }
        let lfh_name_len = read_u16_le(&lfh, 26) as u64;
        let lfh_extra_len = read_u16_le(&lfh, 28) as u64;
        f.seek(SeekFrom::Start(local_off + 30 + lfh_name_len + lfh_extra_len))?;
        let mut comp_bytes = vec![0u8; comp_size];
        f.read_exact(&mut comp_bytes)?;

        let plain = match method {
            0 => comp_bytes,
            8 => {
                let mut dec = DeflateDecoder::new(&comp_bytes[..]);
                let mut buf = Vec::new();
                dec.read_to_end(&mut buf)?;
                buf
            }
            other => bail!("unsupported ZIP compression method {} for '{}'", other, name),
        };
        if crc32fast::hash(&plain) != crc {
            bail!("CRC32 mismatch for '{}'", name);
        }
        out.insert(name, plain);
    }
    Ok(out)
}
