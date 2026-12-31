use anyhow::{Context, Result};
use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tracing::warn;

const DICT_TYPES: &[&str] = &[
    "v",
    "android",
    "dummy",
    "inline_image",
    "ios",
    "k",
    "m",
    "petag",
];

pub struct Dictionary {
    pub language: String,
    db_paths: HashMap<String, PathBuf>,
    connections: Mutex<HashMap<String, Connection>>,
    client_cache: RwLock<HashMap<String, String>>,
    server_dict: HashMap<String, String>,
}

impl Dictionary {
    pub fn open(
        masterdata_dir: &Path,
        language: &str,
        server_dict: HashMap<String, String>,
    ) -> Result<Self> {
        let mut db_paths = HashMap::new();
        for &dt in DICT_TYPES {
            let p = masterdata_dir.join(format!("dictionary_{}_{}.db", language, dt));
            if p.exists() {
                db_paths.insert(dt.to_string(), p);
            } else {
                warn!(path = %p.display(), "Client dictionary DB missing; skipping");
            }
        }
        Ok(Self {
            language: language.to_string(),
            db_paths,
            connections: Mutex::new(HashMap::new()),
            client_cache: RwLock::new(HashMap::new()),
            server_dict,
        })
    }

    pub fn resolve(&self, id: &str) -> String {
        self.resolve_inner(id, true)
    }

    /// Silent dictionary lookup returning `None` when a key does not exist (no `WARN` log).
    pub fn try_resolve(&self, id: &str) -> Option<String> {
        let s = self.resolve_inner(id, false);
        if s.is_empty() || s == id {
            None
        } else {
            Some(s)
        }
    }

    fn resolve_inner(&self, id: &str, warn_missing: bool) -> String {
        if let Some(hit) = self.client_cache.read().get(id) {
            return hit.clone();
        }

        let Some((prefix, key)) = id.split_once('.') else {
            return id.to_string();
        };

        let Some(db_path) = self.db_paths.get(prefix) else {
            return id.to_string();
        };

        let value = {
            let mut conns = self.connections.lock();
            if !conns.contains_key(prefix) {
                match Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .with_context(|| format!("failed to open dictionary {}", db_path.display()))
                {
                    Ok(conn) => {
                        conns.insert(prefix.to_string(), conn);
                    }
                    Err(e) => {
                        warn!(error = %e, "Dictionary open failed");
                        return id.to_string();
                    }
                }
            }
            let conn = conns.get(prefix).unwrap();
            conn.query_row(
                "SELECT message FROM m_dictionary WHERE id = ?1",
                [key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        };

        let resolved = match value {
            Some(msg) => msg,
            None => {
                if warn_missing {
                    warn!(lang = %self.language, key = id, "Client dictionary key missing");
                }
                String::new()
            }
        };

        self.client_cache
            .write()
            .insert(id.to_string(), resolved.clone());
        resolved
    }

    pub fn server_resolve(&self, id: &str) -> Option<&str> {
        self.server_dict.get(id).map(String::as_str)
    }

    pub fn universal_resolve(&self, id: &str) -> String {
        if let Some(v) = self.server_dict.get(id) {
            return v.clone();
        }
        self.resolve(id)
    }

    pub fn resolve_server_localized_text(&self, text: &str) -> String {
        text.split(' ')
            .map(|word| self.universal_resolve(word))
            .collect::<String>()
    }

    pub fn loaded_dict_count(&self) -> usize {
        self.db_paths.len()
    }
}
