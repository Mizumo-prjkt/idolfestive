use anyhow::{Context, Result, bail};
use idolfestive_core::PhaseTimer;
use idolfestive_core::config::PLATFORMS;
use idolfestive_core::resolver::{RegionInitMode, ResolvedPaths};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize)]
pub struct MetapackInfo {
    pub metapack_name: String,
    pub file_size: i64,
    pub category: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackInfo {
    pub pack_name: String,
    pub file_size: i64,
    pub metapack_name: Option<String>,
    pub metapack_offset: i64,
    pub category: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadData {
    pub locale: String,
    pub file: String,
    pub is_entire_file: bool,
    pub start: i64,
    pub size: i64,
}

/// Compact in-memory lookup index across all available `asset_{a,i}_{lang}.db` files.
/// Deduplicates pack/metapack rows across platforms and languages using SQL DISTINCT.
#[derive(Debug, Default)]
pub struct AssetIndex {
    pub name_to_locale: HashMap<String, String>,
    pub metapacks: HashMap<String, MetapackInfo>,
    pub packs: HashMap<String, PackInfo>,
}

impl AssetIndex {
    pub fn load_from_paths(paths: &ResolvedPaths) -> Result<Self> {
        Self::load_from_paths_for(paths, RegionInitMode::All)
    }

    pub fn load_from_paths_for(
        paths: &ResolvedPaths,
        region_mode: RegionInitMode,
    ) -> Result<Self> {
        let timer = PhaseTimer::start("asset_index_load");
        let mut index = Self::default();
        let mut db_files_loaded = 0usize;

        for (region, res) in paths.active_regions_for(region_mode)? {
            let langs = region_mode.languages_for(region);
            for lang in langs {
                for plat in PLATFORMS {
                    let db_path = res
                        .canonical_path
                        .join(format!("asset_{}_{}.db", plat, lang));
                    if !db_path.exists() {
                        warn!(path = %db_path.display(), "Asset DB missing; skipping");
                        continue;
                    }
                    index.load_single_db(lang, &db_path)?;
                    db_files_loaded += 1;
                }
            }
        }

        timer.finish(format!(
            "region_mode={} asset_dbs={} metapacks={} packs={}",
            region_mode,
            db_files_loaded,
            index.metapacks.len(),
            index.packs.len()
        ));
        Ok(index)
    }

    pub fn load_single_db(&mut self, locale: &str, db_path: &Path) -> Result<()> {
        let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("failed to open asset DB {}", db_path.display()))?;

        let mut new_meta = 0usize;
        {
            let mut stmt = conn.prepare(
                "SELECT metapack_name, file_size, category FROM metapack",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(MetapackInfo {
                    metapack_name: row.get(0)?,
                    file_size: row.get(1)?,
                    category: row.get(2)?,
                })
            })?;
            for row in rows {
                let mp = row?;
                if let Some(prev) = self.metapacks.get(&mp.metapack_name) {
                    if prev.file_size != mp.file_size || prev.category != mp.category {
                        bail!(
                            "metapack conflict for {}: {:?} vs {:?}",
                            mp.metapack_name,
                            prev,
                            mp
                        );
                    }
                } else {
                    self.name_to_locale
                        .insert(mp.metapack_name.clone(), locale.to_string());
                    self.metapacks.insert(mp.metapack_name.clone(), mp);
                    new_meta += 1;
                }
            }
        }

        let mut new_packs = 0usize;
        {
            // DISTINCT avoids allocating millions of duplicate (package_key, pack_name) rows.
            let mut stmt = conn.prepare(
                "SELECT DISTINCT pack_name, file_size, metapack_name, metapack_offset, category \
                 FROM m_asset_package_mapping",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(PackInfo {
                    pack_name: row.get(0)?,
                    file_size: row.get(1)?,
                    metapack_name: row.get(2)?,
                    metapack_offset: row.get(3)?,
                    category: row.get(4)?,
                })
            })?;
            for row in rows {
                let pack = row?;
                if self.metapacks.contains_key(&pack.pack_name) {
                    bail!(
                        "name collision between pack and metapack: {}",
                        pack.pack_name
                    );
                }
                if let Some(prev) = self.packs.get(&pack.pack_name) {
                    if prev.file_size != pack.file_size {
                        bail!(
                            "pack size conflict for {}: {} vs {}",
                            pack.pack_name,
                            prev.file_size,
                            pack.file_size
                        );
                    }
                } else {
                    self.name_to_locale
                        .insert(pack.pack_name.clone(), locale.to_string());
                    self.packs.insert(pack.pack_name.clone(), pack);
                    new_packs += 1;
                }
            }
        }

        info!(
            db = %db_path.file_name().unwrap_or_default().to_string_lossy(),
            locale,
            new_metapacks = new_meta,
            new_packs = new_packs,
            "Indexed asset DB"
        );
        Ok(())
    }

    pub fn get_download_data(&self, pack_name: &str) -> Result<DownloadData> {
        if self.metapacks.contains_key(pack_name) {
            return Ok(DownloadData {
                locale: self
                    .name_to_locale
                    .get(pack_name)
                    .cloned()
                    .unwrap_or_default(),
                file: pack_name.to_string(),
                is_entire_file: true,
                start: 0,
                size: 0,
            });
        }

        let pack = self
            .packs
            .get(pack_name)
            .with_context(|| format!("unknown asset pack '{}'", pack_name))?;

        match &pack.metapack_name {
            None => Ok(DownloadData {
                locale: self
                    .name_to_locale
                    .get(pack_name)
                    .cloned()
                    .unwrap_or_default(),
                file: pack_name.to_string(),
                is_entire_file: true,
                start: 0,
                size: 0,
            }),
            Some(mp_name) => Ok(DownloadData {
                locale: self
                    .name_to_locale
                    .get(mp_name)
                    .cloned()
                    .unwrap_or_default(),
                file: mp_name.clone(),
                is_entire_file: false,
                start: pack.metapack_offset,
                size: pack.file_size,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use idolfestive_core::{DataSourceMode, ResolvedPaths};
    use std::path::PathBuf;

    #[test]
    fn loads_real_gl_asset_database_cleanly() {
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Ok(paths) = ResolvedPaths::resolve(&ws, None, DataSourceMode::Auto) else {
            return;
        };
        let Some(gl_dir) = paths.gl_db_dir.as_ref() else {
            return;
        };
        let db = gl_dir.canonical_path.join("asset_a_en.db");
        if !db.exists() {
            return;
        }
        let mut idx = AssetIndex::default();
        idx.load_single_db("en", &db).unwrap();
        assert!(!idx.metapacks.is_empty());
        assert!(!idx.packs.is_empty());

        let first_mp = idx.metapacks.keys().next().unwrap().clone();
        let dd = idx.get_download_data(&first_mp).unwrap();
        assert!(dd.is_entire_file);
        assert_eq!(dd.file, first_mp);
    }
}
