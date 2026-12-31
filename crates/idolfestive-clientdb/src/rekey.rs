use anyhow::{Context, Result, bail};
use idolfestive_core::config::{GL_LANGUAGES, JP_LANGUAGES, PLATFORMS};
use idolfestive_core::resolver::{LocaleRegion, RegionInitMode, ResolvedPaths};
use idolfestive_core::{HwdKeyset, PhaseTimer, xor_bytes};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use md5::Md5;
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use tracing::{info, warn};

use crate::manifest::{FileReference, Manifest};

const STREAM_CHUNK: usize = 64 * 1024;
const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

#[derive(Debug, Clone, Serialize)]
pub struct RegionSyncReport {
    pub region: String,
    pub master_version: String,
    pub manifest_count: usize,
    pub checked_files: usize,
    pub rekeyed_files: usize,
    pub missing_encrypted_files: usize,
    pub read_only_skipped_writes: usize,
}

pub fn fold_md5_version(version_bytes: &[u8]) -> String {
    let sum = Md5::digest(version_bytes);
    let half = sum.len() / 2;
    hex::encode(xor_bytes(&sum[..half], &sum[half..]))
}

pub fn streaming_sha1_and_size(path: &Path) -> Result<([u8; 20], u64)> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let empty: [u8; 20] = Sha1::digest([]).into();
            return Ok((empty, 0));
        }
        Err(e) => return Err(e).with_context(|| format!("failed to open {}", path.display())),
    };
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
    Ok((hasher.finalize().into(), total))
}

struct HwdSha1Writer<W: Write> {
    inner: W,
    keyset: HwdKeyset,
    hasher: Sha1,
    written: usize,
    scratch: Vec<u8>,
}

impl<W: Write> HwdSha1Writer<W> {
    fn new(inner: W, keyset: HwdKeyset) -> Self {
        Self {
            inner,
            keyset,
            hasher: Sha1::new(),
            written: 0,
            scratch: Vec::with_capacity(STREAM_CHUNK),
        }
    }

    fn finish(mut self) -> Result<([u8; 20], usize)> {
        self.inner.flush()?;
        Ok((self.hasher.finalize().into(), self.written))
    }
}

impl<W: Write> Write for HwdSha1Writer<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.scratch.clear();
        self.scratch.extend_from_slice(buf);
        self.keyset.apply_buffer(&mut self.scratch);
        self.hasher.update(&self.scratch);
        self.inner.write_all(&self.scratch)?;
        self.written += self.scratch.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Streams plaintext SQLite -> raw deflate -> HwdKeyset XOR -> disk + SHA1, using ~128 KiB RAM.
pub fn rekey_file_streaming(
    in_path: &Path,
    out_path: &Path,
    file_ref: &mut FileReference,
    base_key: HwdKeyset,
) -> Result<()> {
    if out_path.exists() {
        let (digest, size) = streaming_sha1_and_size(out_path)?;
        file_ref.size = size as usize;
        file_ref.encrypted_sha = hex::encode(digest);
        return Ok(());
    }

    let in_file =
        File::open(in_path).with_context(|| format!("failed to open {}", in_path.display()))?;
    let mut reader = BufReader::with_capacity(STREAM_CHUNK, in_file);

    let mut header = [0u8; 16];
    reader
        .read_exact(&mut header)
        .with_context(|| format!("{} is smaller than 16 bytes", in_path.display()))?;
    if &header != SQLITE_MAGIC {
        bail!(
            "{} is missing SQLite header (already encrypted?)",
            in_path.display()
        );
    }

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let keyset = file_ref.derive_keyset(base_key)?;
    let tmp_path = out_path.with_extension("rekey.tmp");
    let out_file = File::create(&tmp_path)
        .with_context(|| format!("failed to create {}", tmp_path.display()))?;
    let buffered = BufWriter::with_capacity(STREAM_CHUNK, out_file);
    let hwd_writer = HwdSha1Writer::new(buffered, keyset);
    let mut deflate = DeflateEncoder::new(hwd_writer, Compression::default());

    deflate.write_all(&header)?;
    let mut buf = [0u8; STREAM_CHUNK];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        deflate.write_all(&buf[..n])?;
    }

    let hwd_writer = deflate.finish()?;
    let (digest, size) = hwd_writer.finish()?;
    fs::rename(&tmp_path, out_path)?;

    file_ref.size = size;
    file_ref.encrypted_sha = hex::encode(digest);
    Ok(())
}

/// Decrypts and inflates a KLab encrypted client DB into memory (for verification/diagnostics).
pub fn decrypt_client_db_to_vec(
    encrypted_path: &Path,
    file_ref: &FileReference,
    base_key: HwdKeyset,
) -> Result<Vec<u8>> {
    let mut cipher = fs::read(encrypted_path)
        .with_context(|| format!("failed to read {}", encrypted_path.display()))?;
    let mut keyset = file_ref.derive_keyset(base_key)?;
    keyset.apply_buffer(&mut cipher);
    let mut decoder = DeflateDecoder::new(&cipher[..]);
    let mut plain = Vec::new();
    decoder.read_to_end(&mut plain).with_context(|| {
        format!(
            "raw deflate inflate failed for {}",
            encrypted_path.display()
        )
    })?;
    Ok(plain)
}

pub fn sync_region(
    region: LocaleRegion,
    db_dir: &Path,
    static_dir: &Path,
    allow_write: bool,
) -> Result<RegionSyncReport> {
    let langs = match region {
        LocaleRegion::Gl => GL_LANGUAGES,
        LocaleRegion::Jp => JP_LANGUAGES,
    };
    sync_region_langs(region, langs, db_dir, static_dir, allow_write)
}

pub fn sync_region_langs(
    region: LocaleRegion,
    langs: &[&str],
    db_dir: &Path,
    static_dir: &Path,
    allow_write: bool,
) -> Result<RegionSyncReport> {
    let timer = PhaseTimer::start(format!("clientdb_sync_{}", region));

    let mut manifest_names = Vec::new();
    for p in PLATFORMS {
        for l in langs {
            manifest_names.push(format!("masterdata_{}_{}", p, l));
        }
    }

    let mut manifests: Vec<(String, Manifest)> = Vec::new();
    let mut plain_sha_cache: HashMap<String, String> = HashMap::new();
    let mut version_bytes = Vec::new();
    let mut old_version = String::new();
    let mut changed_files: HashMap<String, String> = HashMap::new();

    for ref_name in &manifest_names {
        let manifest_path = db_dir.join(ref_name);
        if !manifest_path.exists() {
            warn!(
                region = %region,
                manifest = %manifest_path.display(),
                "Skipping absent manifest file"
            );
            continue;
        }
        let m = Manifest::from_file(&manifest_path)?;
        if old_version.is_empty() {
            old_version = m.version.clone();
        } else if old_version != m.version {
            bail!(
                "manifest version mismatch in {}: {} has {}, expected {}",
                region,
                ref_name,
                m.version,
                old_version
            );
        }

        for f in &m.files {
            let actual_sha = if let Some(cached) = plain_sha_cache.get(&f.name) {
                cached.clone()
            } else {
                let (digest, _) = streaming_sha1_and_size(&db_dir.join(&f.name))?;
                let hex_str = hex::encode(digest);
                plain_sha_cache.insert(f.name.clone(), hex_str.clone());
                hex_str
            };
            if actual_sha != f.sha {
                changed_files.insert(f.name.clone(), actual_sha.clone());
            }
            version_bytes.extend_from_slice(actual_sha.as_bytes());
        }
        manifests.push((ref_name.clone(), m));
    }

    if manifests.is_empty() {
        bail!("no masterdata_* manifests found in {}", db_dir.display());
    }

    let full_langs = match region {
        LocaleRegion::Gl => GL_LANGUAGES,
        LocaleRegion::Jp => JP_LANGUAGES,
    };
    let is_partial_locale_subset = langs.len() < full_langs.len();

    let computed_version = fold_md5_version(&version_bytes);
    // A subset region mode (e.g. EN-only on GL) omits sibling language manifests whose hashes
    // contribute to the combined region version, so verify files against the manifest's existing
    // version whenever no plaintext files changed.
    let version_matches = if is_partial_locale_subset {
        changed_files.is_empty()
    } else {
        computed_version == old_version
    };
    let mut enc_sha_cache: HashMap<PathBuf, String> = HashMap::new();
    let mut checked_files = 0usize;
    let mut rekeyed_files = 0usize;
    let mut missing_encrypted_files = 0usize;
    let mut read_only_skipped_writes = 0usize;

    let active_version = if version_matches {
        info!(
            region = %region,
            version = %old_version,
            allow_write,
            "Manifest version matches plaintext DB hashes; verifying encrypted static DB integrity"
        );
        let version_dir = static_dir.join(&old_version);
        if allow_write {
            fs::create_dir_all(&version_dir)?;
        }

        let mut updated = false;
        for (_, m) in &mut manifests {
            for f in &mut m.files {
                checked_files += 1;
                let existing = version_dir.join(&f.name);
                let actual_enc_sha = if let Some(cached) = enc_sha_cache.get(&existing) {
                    cached.clone()
                } else {
                    let (digest, _) = streaming_sha1_and_size(&existing)?;
                    let hex_str = hex::encode(digest);
                    enc_sha_cache.insert(existing.clone(), hex_str.clone());
                    hex_str
                };

                if actual_enc_sha != f.encrypted_sha {
                    if allow_write {
                        info!(file = %f.name, "Encrypted DB mismatch/missing; rekeying");
                        if existing.exists() {
                            fs::remove_file(&existing)?;
                        }
                        rekey_file_streaming(
                            &db_dir.join(&f.name),
                            &existing,
                            f,
                            HwdKeyset::CLIENT_DB_SPEC,
                        )?;
                        enc_sha_cache.insert(existing, f.encrypted_sha.clone());
                        rekeyed_files += 1;
                        updated = true;
                    } else {
                        missing_encrypted_files += 1;
                        read_only_skipped_writes += 1;
                        warn!(
                            file = %f.name,
                            expected = %f.encrypted_sha,
                            actual = %actual_enc_sha,
                            "Read-only reference mode: skipping rekey write"
                        );
                    }
                }
            }
        }

        if updated && allow_write {
            for (ref_name, m) in &manifests {
                let bytes = m.to_bytes()?;
                fs::write(version_dir.join(ref_name), &bytes)?;
                fs::write(db_dir.join(ref_name), &bytes)?;
            }
        }
        old_version
    } else if allow_write {
        info!(
            region = %region,
            old_version = %old_version,
            new_version = %computed_version,
            changed_count = changed_files.len(),
            "Plaintext DB change detected; building encrypted static version"
        );
        let new_dir = static_dir.join(&computed_version);
        let old_dir = static_dir.join(&old_version);
        fs::create_dir_all(&new_dir)?;

        for (ref_name, m) in &mut manifests {
            m.version = computed_version.clone();
            for f in &mut m.files {
                checked_files += 1;
                let out_file = new_dir.join(&f.name);
                if let Some(new_sha) = changed_files.get(&f.name) {
                    f.sha = new_sha.clone();
                    if out_file.exists() {
                        fs::remove_file(&out_file)?;
                    }
                    rekey_file_streaming(
                        &db_dir.join(&f.name),
                        &out_file,
                        f,
                        HwdKeyset::CLIENT_DB_SPEC,
                    )?;
                    rekeyed_files += 1;
                } else {
                    let prev_file = old_dir.join(&f.name);
                    if prev_file.exists() && !out_file.exists() {
                        fs::copy(&prev_file, &out_file)?;
                    } else if !out_file.exists() {
                        rekey_file_streaming(
                            &db_dir.join(&f.name),
                            &out_file,
                            f,
                            HwdKeyset::CLIENT_DB_SPEC,
                        )?;
                        rekeyed_files += 1;
                    }
                }
            }
            let bytes = m.to_bytes()?;
            fs::write(new_dir.join(ref_name.as_str()), &bytes)?;
            fs::write(db_dir.join(ref_name.as_str()), &bytes)?;
        }
        computed_version
    } else {
        warn!(
            region = %region,
            manifest_version = %old_version,
            computed_version = %computed_version,
            "Read-only reference mode: manifest version differs from plaintext hash; keeping manifest version without mutating reference files"
        );
        read_only_skipped_writes += manifests.len();
        old_version
    };

    let report = RegionSyncReport {
        region: region.to_string(),
        master_version: active_version.clone(),
        manifest_count: manifests.len(),
        checked_files,
        rekeyed_files,
        missing_encrypted_files,
        read_only_skipped_writes,
    };
    timer.finish(format!(
        "version={} manifests={} checked={} rekeyed={} ro_skips={}",
        report.master_version,
        report.manifest_count,
        report.checked_files,
        report.rekeyed_files,
        report.read_only_skipped_writes
    ));
    Ok(report)
}

pub fn sync_all_regions(
    paths: &ResolvedPaths,
    force_write_ref: bool,
) -> Result<HashMap<String, RegionSyncReport>> {
    sync_all_regions_for(paths, force_write_ref, RegionInitMode::All)
}

pub fn sync_all_regions_for(
    paths: &ResolvedPaths,
    force_write_ref: bool,
    region_mode: RegionInitMode,
) -> Result<HashMap<String, RegionSyncReport>> {
    let mut reports = HashMap::new();
    for (region, res) in paths.active_regions_for(region_mode)? {
        let langs = region_mode.languages_for(region);
        let allow_write =
            force_write_ref || (!res.read_only_reference && !paths.static_dir.read_only_reference);
        let report = sync_region_langs(
            region,
            langs,
            &res.canonical_path,
            &paths.static_dir.canonical_path,
            allow_write,
        )?;
        reports.insert(region.to_string(), report);
    }
    Ok(reports)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_encrypted_static_db_decrypts_to_exact_plaintext_sqlite() {
        let ref_root = std::env::var_os("IDOLFESTIVE_TEST_DATA_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
        let gl_dir = ref_root.join("assets/db/gl");
        let manifest_path = gl_dir.join("masterdata_a_en");
        if !manifest_path.exists() {
            return;
        }
        let manifest = Manifest::from_file(&manifest_path).unwrap();
        let dict_v = manifest
            .files
            .iter()
            .find(|f| f.name == "dictionary_en_v.db")
            .expect("dictionary_en_v.db in real manifest");

        let enc_path = ref_root
            .join("static")
            .join(&manifest.version)
            .join(&dict_v.name);
        if !enc_path.exists() {
            return;
        }

        let decrypted =
            decrypt_client_db_to_vec(&enc_path, dict_v, HwdKeyset::CLIENT_DB_SPEC).unwrap();
        assert_eq!(&decrypted[..16], SQLITE_MAGIC);

        let actual_plain = fs::read(gl_dir.join(&dict_v.name)).unwrap();
        assert_eq!(
            decrypted, actual_plain,
            "decrypted static DB must equal plaintext SQLite byte-for-byte"
        );
    }
}
