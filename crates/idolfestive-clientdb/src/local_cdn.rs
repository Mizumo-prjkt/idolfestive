use anyhow::{Context, Result, bail};
use idolfestive_core::{ResolvedPaths, RuntimeConfig, inspect_adb};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};
use tracing::{info, warn};

use crate::asset_index::AssetIndex;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedTarEntry {
    name: String,
    data_offset: u64,
    size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedTarIndex {
    canonical_path: String,
    size_bytes: u64,
    mtime_secs: u64,
    entries: Vec<CachedTarEntry>,
}

fn file_mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TarArchiveSummary {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub entry_count: usize,
    pub index_ms: f64,
}

#[derive(Debug, Clone)]
pub enum LocalAssetLocation {
    File(PathBuf),
    TarSlice {
        archive_idx: usize,
        data_offset: u64,
        size: u64,
    },
}

/// Zero-extraction local CDN index backing `/static`, `/static_map`, `/static_api`, and `/static_virtual`.
/// Indexes uncompressed POSIX/USTAR `.tar` archives by seeking over payloads without extracting them,
/// and also discovers unpacked `meta*/` or `pkg*/` directories.
#[derive(Debug, Default)]
pub struct LocalCdnStore {
    pub tar_archives: Vec<TarArchiveSummary>,
    pub unpacked_roots: Vec<PathBuf>,
    entries: HashMap<String, LocalAssetLocation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineCheckItem {
    pub key: String,
    pub label: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineReadinessReport {
    pub fully_independent: bool,
    pub indexed_assets: usize,
    pub tar_archive_count: usize,
    pub unpacked_root_count: usize,
    pub matched_metapacks: Option<usize>,
    pub total_metapacks: Option<usize>,
    pub checks: Vec<OfflineCheckItem>,
    pub blocking_reasons: Vec<String>,
}

fn parse_tar_octal(field: &[u8]) -> u64 {
    // Handle GNU base-256 binary sizes (high bit set on byte 0) as well as standard ASCII octal.
    if let Some(&first) = field.first()
        && (first & 0x80) != 0
    {
        let mut acc = u64::from(first & 0x7F);
        for &b in &field[1..] {
            acc = (acc << 8) | u64::from(b);
        }
        return acc;
    }
    let s = std::str::from_utf8(field)
        .unwrap_or("")
        .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    if s.is_empty() {
        return 0;
    }
    u64::from_str_radix(s, 8).unwrap_or(0)
}

fn parse_tar_cstr(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn extract_asset_basename(raw_path: &str) -> Option<String> {
    let trimmed = raw_path.trim().trim_end_matches('/');
    let base = trimmed.rsplit('/').next()?;
    if base.is_empty() || base.starts_with('.') {
        return None;
    }
    Some(base.to_string())
}

fn parse_pax_path(pax_bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(pax_bytes).ok()?;
    for line in text.lines() {
        if let Some((_, kv)) = line.split_once(' ')
            && let Some(val) = kv.strip_prefix("path=")
        {
            return Some(val.to_string());
        }
    }
    None
}

impl LocalCdnStore {
    /// Returns the deduplicated list of directories scanned automatically when
    /// `local_cdn_path` is blank (checked in order, up to 2 directory levels deep).
    pub fn default_search_dirs(paths: &ResolvedPaths) -> Vec<PathBuf> {
        let raw = [
            paths.workspace_root.join("static"),
            paths.static_dir.canonical_path.clone(),
        ];
        let mut out: Vec<PathBuf> = Vec::new();
        for dir in raw {
            let normalized = fs::canonicalize(&dir).unwrap_or(dir);
            if !out.contains(&normalized) {
                out.push(normalized);
            }
        }
        out
    }

    pub fn discover(paths: &ResolvedPaths, explicit_path: Option<&str>) -> Self {
        let mut store = Self::default();
        let mut tar_candidates: Vec<PathBuf> = Vec::new();
        let mut dir_candidates: Vec<PathBuf> = Vec::new();

        let has_explicit = explicit_path
            .map(str::trim)
            .is_some_and(|raw| !raw.is_empty());

        if let Some(raw) = explicit_path.map(str::trim).filter(|s| !s.is_empty()) {
            let p = PathBuf::from(raw);
            if p.is_file() {
                tar_candidates.push(p);
            } else if p.is_dir() {
                dir_candidates.push(p.clone());
                collect_cdn_candidates(&p, 2, &mut tar_candidates, &mut dir_candidates);
            }
        } else {
            // On Android Standalone, .tar archives imported via SAF/USB live directly inside
            // the app-internal workspace root (/data/data/.../files/sifas-*.tar).
            #[cfg(target_os = "android")]
            if paths.workspace_root.is_dir() {
                collect_cdn_candidates(
                    &paths.workspace_root,
                    1,
                    &mut tar_candidates,
                    &mut dir_candidates,
                );
            }

            // Legacy auto-discovery across reference directories is deprecated; only run if the
            // caller explicitly requested deprecated DataSourceMode::Auto.
            if paths.requested_mode == idolfestive_core::DataSourceMode::Auto {
                warn!(
                    "Auto path search for local CDN assets is deprecated; set local_cdn_path explicitly in Settings -> Assets & CDN"
                );
                for dir in Self::default_search_dirs(paths) {
                    if !dir.is_dir() {
                        continue;
                    }
                    collect_cdn_candidates(&dir, 2, &mut tar_candidates, &mut dir_candidates);
                }
            }
        }
        let _ = has_explicit;

        let mut seen_tars: Vec<(PathBuf, String, u64)> = Vec::new();
        let cache_dir = paths.workspace_root.join(".cache");
        for tar_path in tar_candidates {
            let canon = fs::canonicalize(&tar_path).unwrap_or(tar_path);
            let fname = canon
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let size = fs::metadata(&canon).map(|m| m.len()).unwrap_or(0);
            // Skip duplicate copies of the exact same tar archive (same filename and byte size).
            if seen_tars
                .iter()
                .any(|(p, n, sz)| *p == canon || (!fname.is_empty() && *n == fname && *sz == size))
            {
                continue;
            }
            seen_tars.push((canon.clone(), fname, size));
            if let Err(err) = store.index_tar_archive_cached(&canon, Some(&cache_dir)) {
                warn!(path = %canon.display(), error = %err, "Failed to index local CDN tar archive");
            }
        }

        let mut seen_dirs = Vec::new();
        for dir_path in dir_candidates {
            let canon = fs::canonicalize(&dir_path).unwrap_or(dir_path);
            if seen_dirs.contains(&canon) {
                continue;
            }
            seen_dirs.push(canon.clone());
            store.index_unpacked_dir(&canon);
        }

        info!(
            tar_archives = store.tar_archives.len(),
            unpacked_roots = store.unpacked_roots.len(),
            indexed_assets = store.entries.len(),
            "Local offline CDN index ready"
        );
        store
    }

    pub fn index_tar_archive(&mut self, tar_path: &Path) -> Result<TarArchiveSummary> {
        self.index_tar_archive_cached(tar_path, None)
    }

    pub fn index_tar_archive_cached(
        &mut self,
        tar_path: &Path,
        cache_dir: Option<&Path>,
    ) -> Result<TarArchiveSummary> {
        let started = Instant::now();
        let size_bytes = fs::metadata(tar_path)
            .with_context(|| format!("failed to stat tar archive {}", tar_path.display()))?
            .len();
        let mtime_secs = file_mtime_secs(tar_path);
        let canon_str = tar_path.display().to_string();
        let archive_idx = self.tar_archives.len();

        let cache_file = cache_dir.map(|dir| {
            let fname = tar_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "cdn".into());
            dir.join(format!("{}.index.json", fname))
        });

        if let Some(cf) = &cache_file
            && let Ok(raw) = fs::read_to_string(cf)
            && let Ok(cached) = serde_json::from_str::<CachedTarIndex>(&raw)
            && cached.canonical_path == canon_str
            && cached.size_bytes == size_bytes
            && cached.mtime_secs == mtime_secs
        {
            let entry_count = cached.entries.len();
            for e in cached.entries {
                self.entries.entry(e.name).or_insert(LocalAssetLocation::TarSlice {
                    archive_idx,
                    data_offset: e.data_offset,
                    size: e.size,
                });
            }
            let summary = TarArchiveSummary {
                path: tar_path.to_path_buf(),
                size_bytes,
                entry_count,
                index_ms: started.elapsed().as_secs_f64() * 1000.0,
            };
            self.tar_archives.push(summary.clone());
            return Ok(summary);
        }

        let mut file = File::open(tar_path)
            .with_context(|| format!("failed to open tar archive {}", tar_path.display()))?;
        let mut header = [0u8; 512];
        let mut offset = 0u64;
        let mut entry_count = 0usize;
        let mut pending_long_name: Option<String> = None;
        let mut cached_entries = Vec::new();

        while offset + 512 <= size_bytes {
            file.read_exact(&mut header)?;
            offset += 512;

            if header.iter().all(|&b| b == 0) {
                break;
            }

            let file_size = parse_tar_octal(&header[124..136]);
            let typeflag = header[156];
            let padded_size = (file_size + 511) & !511;

            if typeflag == b'L' {
                let mut name_buf = vec![0u8; file_size as usize];
                file.read_exact(&mut name_buf)?;
                let rem = (padded_size - file_size) as i64;
                if rem > 0 {
                    file.seek(SeekFrom::Current(rem))?;
                }
                offset += padded_size;
                pending_long_name = Some(parse_tar_cstr(&name_buf));
                continue;
            }

            if typeflag == b'x' {
                let mut pax_buf = vec![0u8; file_size as usize];
                file.read_exact(&mut pax_buf)?;
                let rem = (padded_size - file_size) as i64;
                if rem > 0 {
                    file.seek(SeekFrom::Current(rem))?;
                }
                offset += padded_size;
                pending_long_name = parse_pax_path(&pax_buf);
                continue;
            }

            let raw_name = if let Some(long) = pending_long_name.take() {
                long
            } else {
                let name = parse_tar_cstr(&header[0..100]);
                let prefix = parse_tar_cstr(&header[345..500]);
                if prefix.is_empty() {
                    name
                } else {
                    format!("{}/{}", prefix, name)
                }
            };

            let data_offset = offset;
            if (typeflag == 0 || typeflag == b'0')
                && file_size > 0
                && let Some(base) = extract_asset_basename(&raw_name)
            {
                if cache_file.is_some() {
                    cached_entries.push(CachedTarEntry {
                        name: base.clone(),
                        data_offset,
                        size: file_size,
                    });
                }
                self.entries.entry(base).or_insert(LocalAssetLocation::TarSlice {
                    archive_idx,
                    data_offset,
                    size: file_size,
                });
                entry_count += 1;
            }

            if padded_size > 0 {
                file.seek(SeekFrom::Current(padded_size as i64))?;
                offset += padded_size;
            }
        }

        if let Some(cf) = cache_file
            && let Some(parent) = cf.parent()
            && fs::create_dir_all(parent).is_ok()
        {
            let payload = CachedTarIndex {
                canonical_path: canon_str,
                size_bytes,
                mtime_secs,
                entries: cached_entries,
            };
            if let Ok(json) = serde_json::to_string(&payload) {
                let tmp = cf.with_extension("json.tmp");
                if fs::write(&tmp, json).is_ok() {
                    let _ = fs::rename(&tmp, &cf);
                }
            }
        }

        let summary = TarArchiveSummary {
            path: tar_path.to_path_buf(),
            size_bytes,
            entry_count,
            index_ms: started.elapsed().as_secs_f64() * 1000.0,
        };
        self.tar_archives.push(summary.clone());
        Ok(summary)
    }

    fn index_unpacked_dir(&mut self, root: &Path) {
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        let mut found_any = false;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if (name.starts_with("meta") || name.starts_with("pkg"))
                    && let Ok(sub) = fs::read_dir(&p)
                {
                    for f in sub.flatten() {
                        let fp = f.path();
                        if fp.is_file() {
                            let fname = f.file_name().to_string_lossy().into_owned();
                            self.entries
                                .entry(fname)
                                .or_insert(LocalAssetLocation::File(fp));
                            found_any = true;
                        }
                    }
                }
            }
        }
        if found_any {
            self.unpacked_roots.push(root.to_path_buf());
        }
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub fn asset_size(&self, name: &str) -> Result<Option<u64>> {
        match self.entries.get(name) {
            None => Ok(None),
            Some(LocalAssetLocation::File(path)) => Ok(Some(fs::metadata(path)?.len())),
            Some(LocalAssetLocation::TarSlice { size, .. }) => Ok(Some(*size)),
        }
    }

    pub fn read_range(&self, name: &str, start: u64, size: usize) -> Result<Option<Vec<u8>>> {
        let Some(loc) = self.entries.get(name) else {
            return Ok(None);
        };
        match loc {
            LocalAssetLocation::File(path) => {
                let mut f = File::open(path)?;
                f.seek(SeekFrom::Start(start))?;
                let mut buf = vec![0u8; size];
                f.read_exact(&mut buf)?;
                Ok(Some(buf))
            }
            LocalAssetLocation::TarSlice {
                archive_idx,
                data_offset,
                size: entry_size,
            } => {
                if start.saturating_add(size as u64) > *entry_size {
                    bail!(
                        "range {}+{} exceeds tar entry '{}' size {}",
                        start,
                        size,
                        name,
                        entry_size
                    );
                }
                let tar_path = &self.tar_archives[*archive_idx].path;
                let mut f = File::open(tar_path)?;
                f.seek(SeekFrom::Start(data_offset + start))?;
                let mut buf = vec![0u8; size];
                f.read_exact(&mut buf)?;
                Ok(Some(buf))
            }
        }
    }

    pub fn read_whole(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let Some(total) = self.asset_size(name)? else {
            return Ok(None);
        };
        self.read_range(name, 0, total as usize)
    }

    pub fn evaluate_offline_readiness(
        &self,
        paths: &ResolvedPaths,
        cfg: &RuntimeConfig,
        asset_index: Option<&AssetIndex>,
        check_adb: bool,
    ) -> OfflineReadinessReport {
        let mut checks = Vec::new();
        let mut blocking_reasons = Vec::new();

        let keys_ok = paths.private_key_pem.canonical_path.exists()
            && paths.public_key_pem.canonical_path.exists();
        checks.push(OfflineCheckItem {
            key: "keys".into(),
            label: "Local RSA keys & masterdata".into(),
            passed: keys_ok && !paths.active_regions().is_empty(),
            detail: format!(
                "{} region(s) resolved ({})",
                paths.active_regions().len(),
                paths.effective_mode
            ),
        });
        if !keys_ok {
            blocking_reasons.push("Missing local RSA privatekey.pem / publickey.pem".into());
        }

        let has_local_cdn = self.entry_count() > 0;
        let cdn_source_detail = if !self.tar_archives.is_empty() {
            let names: Vec<String> = self
                .tar_archives
                .iter()
                .map(|t| {
                    format!(
                        "{} ({} entries, {:.2} GiB)",
                        t.path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy(),
                        t.entry_count,
                        t.size_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
                    )
                })
                .collect();
            names.join(", ")
        } else if !self.unpacked_roots.is_empty() {
            format!(
                "{} unpacked dir(s), {} entries",
                self.unpacked_roots.len(),
                self.entry_count()
            )
        } else {
            "No local CDN .tar archive or unpacked folder configured (select it in Settings -> Assets & CDN; auto path search is deprecated)".into()
        };
        checks.push(OfflineCheckItem {
            key: "local_cdn_store".into(),
            label: "Local CDN asset archive".into(),
            passed: has_local_cdn,
            detail: cdn_source_detail,
        });
        if !has_local_cdn {
            blocking_reasons.push(
                "No local CDN path configured. Select your sifas-*-cdn-assets-*.tar or asset folder in Settings -> Assets & CDN (auto path search is deprecated).".into(),
            );
        }

        let (matched_metapacks, total_metapacks) = if let Some(idx) = asset_index {
            let total = idx.metapacks.len();
            let matched = idx
                .metapacks
                .keys()
                .filter(|name| self.contains(name))
                .count();
            let pct = if total > 0 {
                (matched as f64 / total as f64) * 100.0
            } else {
                0.0
            };
            let coverage_ok = total > 0 && matched == total;
            checks.push(OfflineCheckItem {
                key: "metapack_coverage".into(),
                label: "Metapack asset coverage".into(),
                passed: coverage_ok,
                detail: format!("{}/{} metapacks available locally ({:.1}%)", matched, total, pct),
            });
            if !coverage_ok && total > 0 {
                blocking_reasons.push(format!(
                    "{} of {} metapacks are missing from local CDN archive",
                    total.saturating_sub(matched),
                    total
                ));
            }
            (Some(matched), Some(total))
        } else {
            (None, None)
        };

        let cdn_is_local = cfg.is_local_cdn();
        let failsafe_note = match cfg.resolved_fallback_cdn_url() {
            Some(url) => format!("; missing-asset failsafe CDN ON -> {}", url),
            None => "; missing-asset failsafe CDN OFF (strict 404)".to_string(),
        };
        checks.push(OfflineCheckItem {
            key: "cdn_server_mode".into(),
            label: "Server CDN config (config.json)".into(),
            passed: cdn_is_local,
            detail: if cdn_is_local {
                format!(
                    "cdn_server = '{}' (serves over local server/USB{})",
                    cfg.cdn_server, failsafe_note
                )
            } else {
                format!(
                    "cdn_server = '{}' (external internet URL; switch to 'idolfestive'{})",
                    cfg.cdn_server, failsafe_note
                )
            },
        });
        if !cdn_is_local {
            blocking_reasons.push(format!(
                "config.json cdn_server points to external URL '{}'; set to 'idolfestive' for offline USB delivery",
                cfg.cdn_server
            ));
        }

        let partial_ok = cfg.cdn_partial_file_capability == "mapped_file"
            || cfg.cdn_partial_file_capability == "has_range_api"
            || cfg.cdn_partial_file_capability == "static_file";
        checks.push(OfflineCheckItem {
            key: "cdn_partial_mode".into(),
            label: "Partial pack delivery mode".into(),
            passed: partial_ok,
            detail: format!(
                "cdn_partial_file_capability = '{}'{}",
                cfg.cdn_partial_file_capability,
                if partial_ok {
                    " (direct local range serving)"
                } else {
                    " (recommended: 'mapped_file')"
                }
            ),
        });
        if !partial_ok {
            blocking_reasons.push(
                "config.json cdn_partial_file_capability is 'nothing'; set to 'mapped_file' for direct local serving".into(),
            );
        }

        if check_adb {
            let preferred = if cfg.adb.preferred_serial.trim().is_empty() {
                None
            } else {
                Some(cfg.adb.preferred_serial.as_str())
            };
            let adb_snap = inspect_adb(preferred);
            let port_spec = format!("tcp:{}", cfg.adb.device_port);
            let has_reverse = adb_snap
                .reverse_rules
                .iter()
                .any(|r| r.local_spec == port_spec);
            checks.push(OfflineCheckItem {
                key: "adb_usb_tunnel".into(),
                label: "USB ADB reverse tunnel".into(),
                passed: has_reverse,
                detail: if has_reverse {
                    format!(
                        "Active on {} ({} -> tcp:{})",
                        adb_snap.active_serial.as_deref().unwrap_or("device"),
                        port_spec,
                        cfg.adb.host_port
                    )
                } else if adb_snap.devices.is_empty() {
                    "No Android device currently attached via ADB".into()
                } else {
                    format!(
                        "Device attached ({}) but no reverse rule for {}",
                        adb_snap.active_serial.as_deref().unwrap_or("device"),
                        port_spec
                    )
                },
            });
        }

        OfflineReadinessReport {
            fully_independent: blocking_reasons.is_empty(),
            indexed_assets: self.entry_count(),
            tar_archive_count: self.tar_archives.len(),
            unpacked_root_count: self.unpacked_roots.len(),
            matched_metapacks,
            total_metapacks,
            checks,
            blocking_reasons,
        }
    }
}

fn collect_cdn_candidates(
    dir: &Path,
    depth: usize,
    tars: &mut Vec<PathBuf>,
    dirs: &mut Vec<PathBuf>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut has_meta_subdir = false;
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if p.is_file() && name.ends_with(".tar") && name.contains("cdn-assets") {
            tars.push(p);
        } else if p.is_dir() {
            if name.starts_with("meta") || name.starts_with("pkg") {
                has_meta_subdir = true;
            } else if depth > 0 {
                collect_cdn_candidates(&p, depth - 1, tars, dirs);
            }
        }
    }
    if has_meta_subdir {
        dirs.push(dir.to_path_buf());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use idolfestive_core::{DataSourceMode, RegionInitMode};

    #[test]
    fn indexes_real_22gb_cdn_tar_and_reads_slice_without_extracting() {
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Ok(paths) = ResolvedPaths::resolve(&ws, None, DataSourceMode::Auto) else {
            return;
        };
        let store = LocalCdnStore::discover(&paths, None);
        if store.tar_archives.is_empty() {
            return;
        }

        assert!(
            store.entry_count() >= 6000,
            "expected >= 6000 metapacks indexed from real GL tar, got {}",
            store.entry_count()
        );
        assert!(store.contains("5v5blo"), "expected known metapack 5v5blo in tar");

        let slice = store.read_range("5v5blo", 0, 64).unwrap().unwrap();
        assert_eq!(slice.len(), 64);

        let asset_idx = AssetIndex::load_from_paths_for(&paths, RegionInitMode::EnOnly).unwrap();
        let mut cfg = RuntimeConfig::default();
        cfg.cdn_server = "idolfestive".into();
        cfg.cdn_partial_file_capability = "mapped_file".into();
        let report = store.evaluate_offline_readiness(&paths, &cfg, Some(&asset_idx), false);
        assert!(
            report.matched_metapacks.unwrap_or(0) > 6000,
            "expected local tar to cover real asset DB metapacks: {:?}",
            report
        );
        eprintln!(
            "Real 22GB tar CDN test OK: archives={}, indexed={}, matched={:?}/{:?}, independent={}, index_ms={:.1}",
            store.tar_archives.len(),
            store.entry_count(),
            report.matched_metapacks,
            report.total_metapacks,
            report.fully_independent,
            store.tar_archives[0].index_ms
        );
    }
}
