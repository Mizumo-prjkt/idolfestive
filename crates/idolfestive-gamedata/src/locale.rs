use anyhow::{Context, Result, bail};
use idolfestive_core::config::{GL_STARTUP_KEY, JP_STARTUP_KEY};
use idolfestive_core::resolver::{LocaleRegion, RegionInitMode, ResolvedPaths};
use rusqlite::{Connection, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use tracing::{info, warn};

use crate::daily_theater_custom::CustomDailyTheaterStore;
use crate::dictionary::Dictionary;
use crate::masterdata::SharedMasterdata;
use crate::serverdata::ServerData;

/// Read-only index of asset keys guaranteed to be pre-downloaded in the active locale's
/// `asset_a_<lang>.db` under `m_asset_package_mapping.package_key IN ('main', 'tutorial')`
/// (textures, sounds, movies).
///
/// Restricting to `main` / `tutorial` packs prevents two Unity freezes on Event Top screens:
/// 1. Pre-EOS pruned keys missing from `asset_a_<lang>.db` (`[LoadTextureBytes] asset data is null`).
/// 2. On-demand `story:*` packs (`auto_delete = 1`, e.g. `:Y` in `7d2sna` or `bgm_0002` in `wxdy1a`)
///    that exist in the DB index but are not downloaded on device until a story is played
///    (`PackReader.ReadBytes failure`).
#[derive(Debug, Clone, Default)]
pub struct AvailableClientAssets {
    pub loaded: bool,
    pub textures: HashSet<String>,
    pub sounds: HashSet<String>,
    pub movies: HashSet<String>,
}

impl AvailableClientAssets {
    pub fn load_for_locale(db_dir: &Path, lang: &str) -> Self {
        let android_db = db_dir.join(format!("asset_a_{}.db", lang));
        let ios_db = db_dir.join(format!("asset_i_{}.db", lang));
        let db_path = if android_db.exists() {
            android_db
        } else if ios_db.exists() {
            ios_db
        } else {
            return Self::default();
        };

        let Ok(conn) = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        else {
            warn!(path = %db_path.display(), "Could not open client asset DB for asset availability checks");
            return Self::default();
        };

        // Load packs that are always downloaded by the game client during initial main download.
        let mut main_packs = HashSet::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT pack_name FROM m_asset_package_mapping \
             WHERE package_key IN ('main', 'tutorial')",
        ) && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0))
        {
            for r in rows.flatten() {
                main_packs.insert(r);
            }
        }
        let filter_by_main = !main_packs.is_empty();

        let mut textures = HashSet::new();
        if let Ok(mut stmt) = conn.prepare("SELECT asset_path, pack_name FROM texture")
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
        {
            for (path, pack) in rows.flatten() {
                if !filter_by_main || main_packs.contains(&pack) {
                    textures.insert(path);
                }
            }
        }

        let mut sounds = HashSet::new();
        if let Ok(mut stmt) =
            conn.prepare("SELECT sheet_name, acb_pack_name, awb_pack_name FROM m_asset_sound")
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
        {
            for (sheet, acb_pack, awb_pack) in rows.flatten() {
                let acb_ok = !filter_by_main || main_packs.contains(&acb_pack);
                let awb_ok = !filter_by_main
                    || awb_pack
                        .as_deref()
                        .is_none_or(|p| p.is_empty() || main_packs.contains(p));
                if acb_ok && awb_ok {
                    sounds.insert(sheet);
                }
            }
        }

        let mut movies = HashSet::new();
        if let Ok(mut stmt) = conn.prepare("SELECT pavement, pack_name FROM m_movie")
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
        {
            for (pavement, pack) in rows.flatten() {
                if !filter_by_main || main_packs.contains(&pack) {
                    movies.insert(pavement);
                }
            }
        }

        Self {
            loaded: !textures.is_empty(),
            textures,
            sounds,
            movies,
        }
    }

    pub fn has_texture(&self, path: &str) -> bool {
        !path.is_empty() && (!self.loaded || self.textures.contains(path))
    }

    pub fn has_sound(&self, path: &str) -> bool {
        !path.is_empty() && (!self.loaded || self.sounds.contains(path))
    }

    pub fn has_movie(&self, path: &str) -> bool {
        !path.is_empty() && (!self.loaded || self.movies.contains(path))
    }

    pub fn pick_texture<'a>(
        &self,
        preferred: Option<&'a str>,
        fallbacks: &[Option<&'a str>],
    ) -> Option<&'a str> {
        if let Some(p) = preferred
            && self.has_texture(p)
        {
            return Some(p);
        }
        for fb in fallbacks {
            if let Some(p) = fb
                && self.has_texture(p)
            {
                return Some(p);
            }
        }
        None
    }

    pub fn pick_sound<'a>(&self, preferred: Option<&'a str>, fallbacks: &[&'a str]) -> Option<&'a str> {
        if let Some(p) = preferred
            && self.has_sound(p)
        {
            return Some(p);
        }
        for &fb in fallbacks {
            if self.has_sound(fb) {
                return Some(fb);
            }
        }
        None
    }
}

pub struct LocaleContext {
    pub language: String,
    pub region: LocaleRegion,
    pub master_version: String,
    pub startup_key: Vec<u8>,
    pub masterdata: Arc<SharedMasterdata>,
    pub dictionary: Arc<Dictionary>,
    pub serverdata: Arc<ServerData>,
    pub custom_daily_theater: Arc<CustomDailyTheaterStore>,
    pub available_assets: Arc<AvailableClientAssets>,
}

pub struct LocaleRegistry {
    pub region_init_mode: RegionInitMode,
    pub locales: HashMap<String, Arc<LocaleContext>>,
    pub default_language: String,
    pub serverdata: Arc<ServerData>,
    pub custom_daily_theater: Arc<CustomDailyTheaterStore>,
}

impl LocaleRegistry {
    pub fn load(
        paths: &ResolvedPaths,
        region_versions: &HashMap<String, String>,
        rebuild_serverdata: bool,
    ) -> Result<Self> {
        Self::load_for(paths, region_versions, rebuild_serverdata, RegionInitMode::All)
    }

    pub fn load_for(
        paths: &ResolvedPaths,
        region_versions: &HashMap<String, String>,
        rebuild_serverdata: bool,
        region_mode: RegionInitMode,
    ) -> Result<Self> {
        let active_regions = paths.active_regions_for(region_mode)?;
        let mut region_masters: HashMap<String, Arc<SharedMasterdata>> = HashMap::new();
        for (region, res) in &active_regions {
            let db_path = res.canonical_path.join("masterdata.db");
            let master = SharedMasterdata::load(&region.to_string(), &db_path)?;
            region_masters.insert(region.to_string(), Arc::new(master));
        }

        let primary_master = region_masters
            .get("gl")
            .or_else(|| region_masters.get("jp"))
            .context("no masterdata loaded for any region")?
            .clone();

        let serverdata = Arc::new(ServerData::init_and_load(
            paths,
            &primary_master,
            rebuild_serverdata,
        )?);
        let custom_daily_theater = Arc::new(CustomDailyTheaterStore::open(
            &paths.daily_theater_custom_db,
        )?);

        let mut locales = HashMap::new();
        for (region, res) in active_regions {
            let r_key = region.to_string();
            let master = region_masters[&r_key].clone();
            let version = region_versions
                .get(&r_key)
                .cloned()
                .unwrap_or_else(|| match region {
                    LocaleRegion::Gl => idolfestive_core::config::DEFAULT_MASTER_VERSION_GL.into(),
                    LocaleRegion::Jp => idolfestive_core::config::DEFAULT_MASTER_VERSION_JP.into(),
                });
            let langs = region_mode.languages_for(region);
            let startup_key: &[u8] = match region {
                LocaleRegion::Gl => GL_STARTUP_KEY,
                LocaleRegion::Jp => JP_STARTUP_KEY,
            };

            for &lang in langs {
                let sdict = serverdata
                    .server_dictionaries
                    .get(lang)
                    .cloned()
                    .unwrap_or_default();
                let dict = Dictionary::open(&res.canonical_path, lang, sdict)?;
                let avail_assets = AvailableClientAssets::load_for_locale(&res.canonical_path, lang);
                info!(
                    lang,
                    region = %region,
                    region_mode = %region_mode,
                    master_version = %version,
                    client_dicts = dict.loaded_dict_count(),
                    client_textures = avail_assets.textures.len(),
                    client_sounds = avail_assets.sounds.len(),
                    client_movies = avail_assets.movies.len(),
                    "Registered locale context (shared region masterdata)"
                );
                locales.insert(
                    lang.to_string(),
                    Arc::new(LocaleContext {
                        language: lang.to_string(),
                        region,
                        master_version: version.clone(),
                        startup_key: startup_key.to_vec(),
                        masterdata: master.clone(),
                        dictionary: Arc::new(dict),
                        serverdata: serverdata.clone(),
                        custom_daily_theater: custom_daily_theater.clone(),
                        available_assets: Arc::new(avail_assets),
                    }),
                );
            }
        }

        if locales.is_empty() {
            bail!("failed to initialize any locale for region mode {}", region_mode);
        }

        let default_language = if locales.contains_key("en") {
            "en".to_string()
        } else if locales.contains_key("ja") {
            "ja".to_string()
        } else {
            locales.keys().next().unwrap().clone()
        };

        Ok(Self {
            region_init_mode: region_mode,
            locales,
            default_language,
            serverdata,
            custom_daily_theater,
        })
    }

    pub fn get(&self, lang: Option<&str>) -> Arc<LocaleContext> {
        if let Some(l) = lang
            && let Some(ctx) = self.locales.get(l)
        {
            return ctx.clone();
        }
        self.locales[&self.default_language].clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use idolfestive_core::{DataSourceMode, MemorySnapshot};
    use std::path::PathBuf;

    #[test]
    fn loads_real_gl_masterdata_dictionary_and_serverdata() {
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Ok(mut paths) = ResolvedPaths::resolve(&ws, None, DataSourceMode::Auto) else {
            return;
        };
        // Use a dedicated temp file for test serverdata.db so workspace stays clean during tests.
        let tmp_db = std::env::temp_dir().join("idolfestive_rs_test_serverdata.db");
        let _ = std::fs::remove_file(&tmp_db);
        paths.serverdata_db = tmp_db.clone();

        let versions = HashMap::new();
        let reg = LocaleRegistry::load(&paths, &versions, true).expect("load real gamedata");
        let en = reg.get(Some("en"));
        assert!(en.masterdata.cards.len() > 500, "expected real cards");
        assert_eq!(en.masterdata.members.len(), 30, "expected 30 SIFAS members");
        assert!(!en.masterdata.missions.is_empty());
        assert!(!en.serverdata.gachas.is_empty());
        assert!(!en.serverdata.trades.is_empty());

        let honoka_name = en.dictionary.resolve(&en.masterdata.members[&1].name_key);
        assert!(!honoka_name.is_empty(), "expected resolved real member name");

        let event_summaries =
            en.serverdata
                .events
                .ordered_summaries(&en.language, &en.dictionary, &en.masterdata);
        assert_eq!(
            event_summaries.len(),
            28,
            "expected all 28 official SIFAS events (7 Story + 21 Exchange)"
        );
        for summary in &event_summaries {
            assert!(
                !summary.name.starts_with("Exchange Event #")
                    && !summary.name.starts_with("Item Exchange Event #")
                    && !summary.name.starts_with("Event #"),
                "expected real resolved event title for #{}, got {:?}",
                summary.event_id,
                summary.name
            );
            assert!(
                !summary.featured_members.is_empty(),
                "expected featured idols resolved for event #{} ({})",
                summary.event_id,
                summary.name
            );
        }
        let find_title = |id: i32| {
            event_summaries
                .iter()
                .find(|s| s.event_id == id)
                .map(|s| s.name.as_str())
                .unwrap_or("")
        };
        assert_eq!(find_title(30001), "Secret Party!");
        assert_eq!(find_title(31005), "Hot Spring Rhapsody");
        assert_eq!(find_title(31026), "Flowers for Valentine's");
        assert_eq!(find_title(31041), "Sweet Dreaming");

        let mem = MemorySnapshot::current();
        eprintln!(
            "Real gamedata test OK: member[1]={}, cards={}, missions={}, gachas={}, trades={}, mem={:?}",
            honoka_name,
            en.masterdata.cards.len(),
            en.masterdata.missions.len(),
            en.serverdata.gachas.len(),
            en.serverdata.trades.len(),
            mem
        );
        let _ = std::fs::remove_file(&tmp_db);
    }
}
