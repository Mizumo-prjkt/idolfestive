use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub const STOCK_PATCHES_REL_DIR: &str = "android/stock_patches";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaHunk {
    pub offset: usize,
    pub orig_hex: String,
    pub new_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockFileDelta {
    pub entry_name: String,
    pub expected_size: usize,
    pub source_sha256: String,
    pub target_sha256: String,
    pub hunks: Vec<DeltaHunk>,
}

impl StockFileDelta {
    pub fn total_patched_bytes(&self) -> usize {
        self.hunks.iter().map(|h| h.new_hex.len() / 2).sum()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockDeltaManifest {
    pub schema_version: u32,
    pub id: String,
    pub region: String,
    pub app_version: String,
    pub description: String,
    pub files: Vec<StockFileDelta>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Computes a compact hunk-based binary delta between two equal-size binary files.
pub fn diff_equal_size_files(
    entry_name: &str,
    stock: &[u8],
    patched: &[u8],
) -> Result<StockFileDelta> {
    if stock.len() != patched.len() {
        bail!(
            "cannot create in-place delta for '{}': size differs ({} vs {})",
            entry_name,
            stock.len(),
            patched.len()
        );
    }
    let mut hunks = Vec::new();
    let mut i = 0usize;
    while i < stock.len() {
        if stock[i] != patched[i] {
            let start = i;
            while i < stock.len() && stock[i] != patched[i] {
                i += 1;
            }
            hunks.push(DeltaHunk {
                offset: start,
                orig_hex: hex::encode(&stock[start..i]),
                new_hex: hex::encode(&patched[start..i]),
            });
        } else {
            i += 1;
        }
    }
    Ok(StockFileDelta {
        entry_name: entry_name.to_string(),
        expected_size: stock.len(),
        source_sha256: sha256_hex(stock),
        target_sha256: sha256_hex(patched),
        hunks,
    })
}

/// Applies a SHA-256-verified binary delta to `orig`, failing cleanly if size, source hash,
/// any original hunk byte, or target hash does not match.
pub fn apply_file_delta(orig: &[u8], delta: &StockFileDelta) -> Result<Vec<u8>> {
    if orig.len() != delta.expected_size {
        bail!(
            "delta '{}' size mismatch: got {} bytes, expected {}",
            delta.entry_name,
            orig.len(),
            delta.expected_size
        );
    }
    let actual_src = sha256_hex(orig);
    if !actual_src.eq_ignore_ascii_case(&delta.source_sha256) {
        bail!(
            "delta '{}' source SHA-256 mismatch (got {}, expected {})",
            delta.entry_name,
            &actual_src[..16],
            &delta.source_sha256[..16.min(delta.source_sha256.len())]
        );
    }

    let mut out = orig.to_vec();
    for hunk in &delta.hunks {
        let orig_bytes = hex::decode(&hunk.orig_hex)
            .with_context(|| format!("invalid orig_hex at offset {:#x}", hunk.offset))?;
        let new_bytes = hex::decode(&hunk.new_hex)
            .with_context(|| format!("invalid new_hex at offset {:#x}", hunk.offset))?;
        if orig_bytes.len() != new_bytes.len() {
            bail!(
                "delta '{}' hunk length mismatch at offset {:#x}",
                delta.entry_name,
                hunk.offset
            );
        }
        let end = hunk.offset.saturating_add(orig_bytes.len());
        if end > out.len() {
            bail!(
                "delta '{}' hunk out of bounds at offset {:#x}",
                delta.entry_name,
                hunk.offset
            );
        }
        if out[hunk.offset..end] != orig_bytes[..] {
            bail!(
                "delta '{}' original bytes mismatch at offset {:#x}",
                delta.entry_name,
                hunk.offset
            );
        }
        out[hunk.offset..end].copy_from_slice(&new_bytes);
    }

    let actual_dst = sha256_hex(&out);
    if !actual_dst.eq_ignore_ascii_case(&delta.target_sha256) {
        bail!(
            "delta '{}' post-patch SHA-256 verification failed (got {}, expected {})",
            delta.entry_name,
            &actual_dst[..16],
            &delta.target_sha256[..16.min(delta.target_sha256.len())]
        );
    }

    Ok(out)
}

/// Discovers and loads all `*.delta.json` stock patch manifests under `android/stock_patches/`.
pub fn load_stock_delta_manifests(workspace_root: &Path) -> Vec<(PathBuf, StockDeltaManifest)> {
    let mut dirs = vec![workspace_root.join(STOCK_PATCHES_REL_DIR)];
    if let Ok(cwd) = std::env::current_dir() {
        let cwd_dir = cwd.join(STOCK_PATCHES_REL_DIR);
        if !dirs.contains(&cwd_dir) {
            dirs.push(cwd_dir);
        }
    }

    let mut out = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for dir in dirs {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".delta.json"))
            })
            .collect();
        paths.sort();
        for p in paths {
            let Ok(raw) = fs::read_to_string(&p) else {
                continue;
            };
            let Ok(manifest) = serde_json::from_str::<StockDeltaManifest>(&raw) else {
                continue;
            };
            if manifest.schema_version == 1
                && !manifest.files.is_empty()
                && seen_ids.insert(manifest.id.clone())
            {
                out.push((p, manifest));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_and_apply_file_delta_roundtrips_and_verifies_hashes() {
        let stock = b"hello world stock 3.12.0 binary payload!".to_vec();
        let mut patched = stock.clone();
        patched[6..11].copy_from_slice(b"SIFAS");
        patched[32..39].copy_from_slice(b"PATCHED");

        let delta = diff_equal_size_files("lib/arm64-v8a/test.so", &stock, &patched).unwrap();
        assert_eq!(delta.hunks.len(), 2);
        assert_eq!(delta.total_patched_bytes(), 12);

        let applied = apply_file_delta(&stock, &delta).unwrap();
        assert_eq!(applied, patched);

        // Wrong source bytes must fail SHA-256 pre-check
        assert!(apply_file_delta(&patched, &delta).is_err());
    }
}
