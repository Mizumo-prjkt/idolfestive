use anyhow::{Context, Result, bail};
use chrono::{FixedOffset, TimeZone, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::serverdata::{DailyTheaterData, ServerData};

/// Custom Daily Theater IDs start at 2,000,001 so they never collide with official
/// SIFAS IDs (1,000,001..=1,001,244) or client-bundled `m_daily_theater_archive_client`.
pub const CUSTOM_DAILY_THEATER_ID_START: i32 = 2_000_001;

/// All 30 SIFAS school idols with their `member_master_id`, display name, and Unity
/// Daily Theater speaker tag (`<:th_ch0XXX/>`).
pub const DAILY_THEATER_SPEAKERS: &[(i32, &str, &str)] = &[
    // u's (1..=9)
    (1, "Honoka Kosaka", "<:th_ch0001/>"),
    (2, "Eli Ayase", "<:th_ch0002/>"),
    (3, "Kotori Minami", "<:th_ch0003/>"),
    (4, "Umi Sonoda", "<:th_ch0004/>"),
    (5, "Rin Hoshizora", "<:th_ch0005/>"),
    (6, "Maki Nishikino", "<:th_ch0006/>"),
    (7, "Nozomi Tojo", "<:th_ch0007/>"),
    (8, "Hanayo Koizumi", "<:th_ch0008/>"),
    (9, "Nico Yazawa", "<:th_ch0009/>"),
    // Aqours (101..=109)
    (101, "Chika Takami", "<:th_ch0101/>"),
    (102, "Riko Sakurauchi", "<:th_ch0102/>"),
    (103, "Kanan Matsuura", "<:th_ch0103/>"),
    (104, "Dia Kurosawa", "<:th_ch0104/>"),
    (105, "You Watanabe", "<:th_ch0105/>"),
    (106, "Yoshiko Tsushima", "<:th_ch0106/>"),
    (107, "Hanamaru Kunikida", "<:th_ch0107/>"),
    (108, "Mari Ohara", "<:th_ch0108/>"),
    (109, "Ruby Kurosawa", "<:th_ch0109/>"),
    // Nijigasaki (201..=212)
    (201, "Ayumu Uehara", "<:th_ch0201/>"),
    (202, "Kasumi Nakasu", "<:th_ch0202/>"),
    (203, "Shizuku Osaka", "<:th_ch0203/>"),
    (204, "Karin Asaka", "<:th_ch0204/>"),
    (205, "Ai Miyashita", "<:th_ch0205/>"),
    (206, "Kanata Konoe", "<:th_ch0206/>"),
    (207, "Setsuna Yuki", "<:th_ch0207/>"),
    (208, "Emma Verde", "<:th_ch0208/>"),
    (209, "Rina Tennoji", "<:th_ch0209/>"),
    (210, "Shioriko Mifune", "<:th_ch0210/>"),
    (211, "Mia Taylor", "<:th_ch0211/>"),
    (212, "Lanzhu Zhong", "<:th_ch0212/>"),
];

pub fn speaker_tag_for_member(member_id: i32) -> Option<&'static str> {
    DAILY_THEATER_SPEAKERS
        .iter()
        .find(|(id, _, _)| *id == member_id)
        .map(|(_, _, tag)| *tag)
}

pub fn speaker_name_for_member(member_id: i32) -> &'static str {
    DAILY_THEATER_SPEAKERS
        .iter()
        .find(|(id, _, _)| *id == member_id)
        .map(|(_, name, _)| *name)
        .unwrap_or("Unknown")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyTheaterDialogueLine {
    pub speaker_id: Option<i32>,
    pub text: String,
}

pub fn format_daily_theater_line(member_id: Option<i32>, text: &str) -> String {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return String::new();
    }
    match member_id.and_then(speaker_tag_for_member) {
        Some(tag) => format!("{tag}{cleaned}<:dt_line_end/>"),
        None => format!("{cleaned}<:dt_line_end/>"),
    }
}

/// Parses SIFAS Daily Theater markup (`<:th_ch0XXX/>dialogue<:dt_line_end/>`) into editable lines
/// for visual script composers.
pub fn parse_daily_theater_lines(detail_text: &str) -> Vec<DailyTheaterDialogueLine> {
    let mut out = Vec::new();
    let normalized = detail_text.replace("\r\n", "\n");
    let raw_chunks: Vec<&str> = if normalized.contains("<:dt_line_end/>") {
        normalized.split("<:dt_line_end/>").collect()
    } else {
        normalized.lines().collect()
    };
    for chunk in raw_chunks {
        let trimmed = chunk.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(after_prefix) = trimmed.strip_prefix("<:th_ch0")
            && after_prefix.len() >= 5
            && after_prefix.as_bytes()[3] == b'/'
            && after_prefix.as_bytes()[4] == b'>'
            && let Ok(mid) = after_prefix[..3].parse::<i32>()
        {
            let body = after_prefix[5..].trim().to_string();
            if !body.is_empty() {
                out.push(DailyTheaterDialogueLine {
                    speaker_id: Some(mid),
                    text: body,
                });
            }
        } else {
            out.push(DailyTheaterDialogueLine {
                speaker_id: None,
                text: trimmed.to_string(),
            });
        }
    }
    out
}

pub fn serialize_daily_theater_lines(lines: &[DailyTheaterDialogueLine]) -> String {
    lines
        .iter()
        .map(|l| format_daily_theater_line(l.speaker_id, &l.text))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("")
}

pub fn extract_custom_daily_theater_members(detail_text: &str) -> Vec<i32> {
    let mut members: Vec<i32> = Vec::new();
    let mut rest = detail_text;
    while let Some(pos) = rest.find("<:th_ch0") {
        let after = &rest[pos + 8..];
        if after.len() >= 5 && after.as_bytes()[3] == b'/' && after.as_bytes()[4] == b'>' {
            if let Ok(mid) = after[..3].parse::<i32>()
                && mid > 0
                && !members.contains(&mid)
            {
                members.push(mid);
            }
            rest = &after[5..];
        } else {
            rest = &rest[pos + 8..];
        }
    }
    members.sort_unstable();
    members
}

fn jst_midnight_unix(year: i32, month: i32, day: i32) -> i64 {
    let jst = FixedOffset::east_opt(9 * 3600).expect("valid JST offset");
    jst.with_ymd_and_hms(
        year.clamp(2000, 2100),
        month.clamp(1, 12) as u32,
        day.clamp(1, 31) as u32,
        0,
        0,
        0,
    )
    .single()
    .map(|dt| dt.timestamp())
    .unwrap_or_else(|| Utc::now().timestamp())
}

fn normalize_lang(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "en" | "ja" | "ko" | "zh" => raw.trim().to_ascii_lowercase(),
        _ => "all".to_string(),
    }
}

fn lang_matches(skit_lang: &str, requested_lang: &str) -> bool {
    skit_lang.eq_ignore_ascii_case("all") || skit_lang.eq_ignore_ascii_case(requested_lang)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DailyTheaterDisplayMode {
    Latest,
    RotateDaily,
    Pinned,
}

impl DailyTheaterDisplayMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::RotateDaily => "rotate_daily",
            Self::Pinned => "pinned",
        }
    }

    pub fn parse_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rotate_daily" | "rotate" | "daily" => Self::RotateDaily,
            "pinned" | "pin" => Self::Pinned,
            _ => Self::Latest,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Latest => "Latest skit",
            Self::RotateDaily => "Rotate daily",
            Self::Pinned => "Pinned skit",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyTheaterCustomSettings {
    pub mode: DailyTheaterDisplayMode,
    pub pinned_id: Option<i32>,
    pub prefer_custom_latest: bool,
    pub include_official: bool,
    pub updated_at: i64,
}

impl Default for DailyTheaterCustomSettings {
    fn default() -> Self {
        Self {
            mode: DailyTheaterDisplayMode::Latest,
            pinned_id: None,
            prefer_custom_latest: true,
            include_official: true,
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomDailyTheaterSkit {
    pub daily_theater_id: i32,
    pub lang: String,
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub title: String,
    pub detail_text: String,
    pub published_at: i64,
    pub enabled: bool,
    pub members: Vec<i32>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl CustomDailyTheaterSkit {
    pub fn to_daily_theater_data(&self) -> DailyTheaterData {
        DailyTheaterData {
            lang: self.lang.clone(),
            daily_theater_id: self.daily_theater_id,
            year: self.year,
            month: self.month,
            day: self.day,
            title: self.title.clone(),
            detail_text: self.detail_text.clone(),
            published_at: self.published_at,
            members: self.members.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomDailyTheaterInput {
    pub lang: String,
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub title: String,
    pub detail_text: String,
    pub enabled: bool,
}

/// Dedicated SQLite store (`daily_theater_custom.db`) for custom Daily Theater skits and
/// home-screen rotation/pinning settings. Completely isolated from `serverdata.db` so the
/// original 1,244 official skits are never modified.
pub struct CustomDailyTheaterStore {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl CustomDailyTheaterStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("failed to create parent directory for {}", path.display())
            })?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open custom daily theater DB {}", path.display()))?;
        Self::init_connection(&conn)?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(&conn)?;
        Ok(Self {
            path: PathBuf::from(":memory:"),
            conn: Mutex::new(conn),
        })
    }

    fn init_connection(conn: &Connection) -> Result<()> {
        let _ = conn.busy_timeout(Duration::from_secs(5));
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS dt_settings (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 mode TEXT NOT NULL DEFAULT 'latest',
                 pinned_id INTEGER,
                 prefer_custom_latest INTEGER NOT NULL DEFAULT 1,
                 include_official INTEGER NOT NULL DEFAULT 1,
                 updated_at INTEGER NOT NULL DEFAULT 0
             );
             INSERT OR IGNORE INTO dt_settings (id, mode, pinned_id, prefer_custom_latest, include_official, updated_at)
             VALUES (1, 'latest', NULL, 1, 1, 0);

             CREATE TABLE IF NOT EXISTS dt_custom_skits (
                 daily_theater_id INTEGER PRIMARY KEY,
                 lang TEXT NOT NULL DEFAULT 'all',
                 year INTEGER NOT NULL,
                 month INTEGER NOT NULL,
                 day INTEGER NOT NULL,
                 title TEXT NOT NULL,
                 detail_text TEXT NOT NULL,
                 published_at INTEGER NOT NULL,
                 enabled INTEGER NOT NULL DEFAULT 1,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS dt_custom_skit_members (
                 daily_theater_id INTEGER NOT NULL,
                 member_master_id INTEGER NOT NULL,
                 PRIMARY KEY (daily_theater_id, member_master_id)
             );",
        )?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get_settings(&self) -> Result<DailyTheaterCustomSettings> {
        let conn = self.conn.lock().expect("custom daily theater mutex poisoned");
        let row = conn
            .query_row(
                "SELECT mode, pinned_id, prefer_custom_latest, include_official, updated_at \
                 FROM dt_settings WHERE id = 1",
                [],
                |r| {
                    let mode_raw: String = r.get(0)?;
                    let pinned_id: Option<i32> = r.get(1)?;
                    let prefer_custom_latest: i32 = r.get(2)?;
                    let include_official: i32 = r.get(3)?;
                    let updated_at: i64 = r.get(4)?;
                    Ok(DailyTheaterCustomSettings {
                        mode: DailyTheaterDisplayMode::parse_lossy(&mode_raw),
                        pinned_id: pinned_id.filter(|&v| v > 0),
                        prefer_custom_latest: prefer_custom_latest != 0,
                        include_official: include_official != 0,
                        updated_at,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    pub fn save_settings(
        &self,
        mode: DailyTheaterDisplayMode,
        pinned_id: Option<i32>,
        prefer_custom_latest: bool,
        include_official: bool,
    ) -> Result<DailyTheaterCustomSettings> {
        let cleaned_pinned = pinned_id.filter(|&v| v > 0);
        if mode == DailyTheaterDisplayMode::Pinned && cleaned_pinned.is_none() {
            bail!("Pinned mode requires a valid Daily Theater ID (e.g. 1001244 or 2000001).");
        }
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().expect("custom daily theater mutex poisoned");
        conn.execute(
            "INSERT INTO dt_settings (id, mode, pinned_id, prefer_custom_latest, include_official, updated_at) \
             VALUES (1, ?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(id) DO UPDATE SET \
               mode = excluded.mode, \
               pinned_id = excluded.pinned_id, \
               prefer_custom_latest = excluded.prefer_custom_latest, \
               include_official = excluded.include_official, \
               updated_at = excluded.updated_at",
            params![
                mode.as_str(),
                cleaned_pinned,
                i32::from(prefer_custom_latest),
                i32::from(include_official),
                now
            ],
        )?;
        Ok(DailyTheaterCustomSettings {
            mode,
            pinned_id: cleaned_pinned,
            prefer_custom_latest,
            include_official,
            updated_at: now,
        })
    }

    fn load_members_for_skit(conn: &Connection, id: i32) -> Vec<i32> {
        let mut out = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT member_master_id FROM dt_custom_skit_members \
             WHERE daily_theater_id = ?1 ORDER BY member_master_id ASC",
        ) && let Ok(rows) = stmt.query_map(params![id], |r| r.get::<_, i32>(0))
        {
            for m in rows.flatten() {
                out.push(m);
            }
        }
        out
    }

    pub fn list_skits(&self) -> Result<Vec<CustomDailyTheaterSkit>> {
        let conn = self.conn.lock().expect("custom daily theater mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT daily_theater_id, lang, year, month, day, title, detail_text, \
                    published_at, enabled, created_at, updated_at \
             FROM dt_custom_skits ORDER BY daily_theater_id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(CustomDailyTheaterSkit {
                daily_theater_id: r.get(0)?,
                lang: r.get(1)?,
                year: r.get(2)?,
                month: r.get(3)?,
                day: r.get(4)?,
                title: r.get(5)?,
                detail_text: r.get(6)?,
                published_at: r.get(7)?,
                enabled: r.get::<_, i32>(8)? != 0,
                members: Vec::new(),
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            let mut skit = row?;
            skit.members = Self::load_members_for_skit(&conn, skit.daily_theater_id);
            out.push(skit);
        }
        Ok(out)
    }

    pub fn get_skit(&self, id: i32) -> Result<Option<CustomDailyTheaterSkit>> {
        let conn = self.conn.lock().expect("custom daily theater mutex poisoned");
        let row = conn
            .query_row(
                "SELECT daily_theater_id, lang, year, month, day, title, detail_text, \
                        published_at, enabled, created_at, updated_at \
                 FROM dt_custom_skits WHERE daily_theater_id = ?1",
                params![id],
                |r| {
                    Ok(CustomDailyTheaterSkit {
                        daily_theater_id: r.get(0)?,
                        lang: r.get(1)?,
                        year: r.get(2)?,
                        month: r.get(3)?,
                        day: r.get(4)?,
                        title: r.get(5)?,
                        detail_text: r.get(6)?,
                        published_at: r.get(7)?,
                        enabled: r.get::<_, i32>(8)? != 0,
                        members: Vec::new(),
                        created_at: r.get(9)?,
                        updated_at: r.get(10)?,
                    })
                },
            )
            .optional()?;
        Ok(row.map(|mut skit| {
            skit.members = Self::load_members_for_skit(&conn, skit.daily_theater_id);
            skit
        }))
    }

    fn validate_and_prepare_input(
        input: &CustomDailyTheaterInput,
    ) -> Result<(String, i32, i32, i32, String, String, i64, Vec<i32>)> {
        let title = input.title.trim().to_string();
        if title.is_empty() || title.chars().count() > 120 {
            bail!("Skit title must be between 1 and 120 characters.");
        }
        let mut detail_text = input.detail_text.trim().replace("\r\n", "\n");
        if detail_text.is_empty() {
            bail!("Skit dialogue body cannot be empty.");
        }
        // Normalize plain multi-line text into Unity's `<:dt_line_end/>` line breaks when absent.
        if !detail_text.contains("<:dt_line_end/>") {
            let lines: Vec<String> = detail_text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|l| format!("{l}<:dt_line_end/>"))
                .collect();
            detail_text = lines.join("");
        } else {
            detail_text = detail_text.replace('\n', "");
        }
        let year = input.year.clamp(2019, 2100);
        let month = input.month.clamp(1, 12);
        let day = input.day.clamp(1, 31);
        let lang = normalize_lang(&input.lang);
        let published_at = jst_midnight_unix(year, month, day);
        let members = extract_custom_daily_theater_members(&detail_text);
        Ok((lang, year, month, day, title, detail_text, published_at, members))
    }

    pub fn create_skit(&self, input: &CustomDailyTheaterInput) -> Result<CustomDailyTheaterSkit> {
        let (lang, year, month, day, title, detail_text, published_at, members) =
            Self::validate_and_prepare_input(input)?;
        let now = Utc::now().timestamp();
        let mut conn = self.conn.lock().expect("custom daily theater mutex poisoned");
        let tx = conn.transaction()?;
        let max_existing: Option<i32> = tx
            .query_row("SELECT MAX(daily_theater_id) FROM dt_custom_skits", [], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        let next_id = max_existing
            .map(|m| m.max(CUSTOM_DAILY_THEATER_ID_START - 1) + 1)
            .unwrap_or(CUSTOM_DAILY_THEATER_ID_START);

        tx.execute(
            "INSERT INTO dt_custom_skits \
             (daily_theater_id, lang, year, month, day, title, detail_text, published_at, enabled, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                next_id,
                lang,
                year,
                month,
                day,
                title,
                detail_text,
                published_at,
                i32::from(input.enabled),
                now,
                now
            ],
        )?;
        for &mid in &members {
            tx.execute(
                "INSERT OR IGNORE INTO dt_custom_skit_members (daily_theater_id, member_master_id) \
                 VALUES (?1, ?2)",
                params![next_id, mid],
            )?;
        }
        tx.commit()?;

        Ok(CustomDailyTheaterSkit {
            daily_theater_id: next_id,
            lang,
            year,
            month,
            day,
            title,
            detail_text,
            published_at,
            enabled: input.enabled,
            members,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn update_skit(
        &self,
        id: i32,
        input: &CustomDailyTheaterInput,
    ) -> Result<CustomDailyTheaterSkit> {
        if id < CUSTOM_DAILY_THEATER_ID_START {
            bail!(
                "Cannot modify official skit #{id}; custom skits use IDs >= {CUSTOM_DAILY_THEATER_ID_START}."
            );
        }
        let (lang, year, month, day, title, detail_text, published_at, members) =
            Self::validate_and_prepare_input(input)?;
        let now = Utc::now().timestamp();
        let mut conn = self.conn.lock().expect("custom daily theater mutex poisoned");
        let tx = conn.transaction()?;
        let created_at: Option<i64> = tx
            .query_row(
                "SELECT created_at FROM dt_custom_skits WHERE daily_theater_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(created_at) = created_at else {
            bail!("Custom Daily Theater skit #{id} does not exist.");
        };

        tx.execute(
            "UPDATE dt_custom_skits \
             SET lang = ?2, year = ?3, month = ?4, day = ?5, title = ?6, \
                 detail_text = ?7, published_at = ?8, enabled = ?9, updated_at = ?10 \
             WHERE daily_theater_id = ?1",
            params![
                id,
                lang,
                year,
                month,
                day,
                title,
                detail_text,
                published_at,
                i32::from(input.enabled),
                now
            ],
        )?;
        tx.execute(
            "DELETE FROM dt_custom_skit_members WHERE daily_theater_id = ?1",
            params![id],
        )?;
        for &mid in &members {
            tx.execute(
                "INSERT OR IGNORE INTO dt_custom_skit_members (daily_theater_id, member_master_id) \
                 VALUES (?1, ?2)",
                params![id, mid],
            )?;
        }
        tx.commit()?;

        Ok(CustomDailyTheaterSkit {
            daily_theater_id: id,
            lang,
            year,
            month,
            day,
            title,
            detail_text,
            published_at,
            enabled: input.enabled,
            members,
            created_at,
            updated_at: now,
        })
    }

    pub fn delete_skit(&self, id: i32) -> Result<bool> {
        if id < CUSTOM_DAILY_THEATER_ID_START {
            bail!(
                "Cannot delete official skit #{id}; only custom skits in daily_theater_custom.db can be deleted."
            );
        }
        let mut conn = self.conn.lock().expect("custom daily theater mutex poisoned");
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM dt_custom_skit_members WHERE daily_theater_id = ?1",
            params![id],
        )?;
        let deleted = tx.execute(
            "DELETE FROM dt_custom_skits WHERE daily_theater_id = ?1",
            params![id],
        )?;
        // If this deleted skit was pinned, clear the pin gracefully back to Latest.
        tx.execute(
            "UPDATE dt_settings SET mode = 'latest', pinned_id = NULL \
             WHERE id = 1 AND pinned_id = ?1",
            params![id],
        )?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    fn official_for_lang<'a>(
        serverdata: &'a ServerData,
        lang: &str,
    ) -> Option<&'a std::collections::HashMap<i32, DailyTheaterData>> {
        serverdata
            .daily_theaters
            .get(lang)
            .or_else(|| serverdata.daily_theaters.get("en"))
    }

    fn enabled_custom_for_lang(&self, lang: &str) -> Vec<DailyTheaterData> {
        let Ok(skits) = self.list_skits() else {
            return Vec::new();
        };
        let mut out: Vec<DailyTheaterData> = skits
            .into_iter()
            .filter(|s| s.enabled && lang_matches(&s.lang, lang))
            .map(|s| s.to_daily_theater_data())
            .collect();
        out.sort_by_key(|s| s.daily_theater_id);
        out
    }

    /// Look up any specific skit ID: checks enabled custom skits first, then official `serverdata.db`.
    pub fn resolve_by_id(
        &self,
        serverdata: &ServerData,
        lang: &str,
        id: i32,
    ) -> Option<DailyTheaterData> {
        if let Ok(Some(custom)) = self.get_skit(id)
            && custom.enabled
        {
            return Some(custom.to_daily_theater_data());
        }
        Self::official_for_lang(serverdata, lang)
            .and_then(|m| m.get(&id))
            .cloned()
    }

    /// Resolve "Today's Skit" for the Home screen Daily Theater button according to `dt_settings`.
    pub fn resolve_today_skit(
        &self,
        serverdata: &ServerData,
        lang: &str,
        now_unix: i64,
    ) -> Option<DailyTheaterData> {
        let settings = self.get_settings().unwrap_or_default();
        let custom_pool = self.enabled_custom_for_lang(lang);
        let official_map = Self::official_for_lang(serverdata, lang);

        match settings.mode {
            DailyTheaterDisplayMode::Pinned => {
                if let Some(pid) = settings.pinned_id
                    && let Some(found) = self.resolve_by_id(serverdata, lang, pid)
                {
                    return Some(found);
                }
            }
            DailyTheaterDisplayMode::RotateDaily => {
                let mut pool: Vec<DailyTheaterData> = Vec::new();
                if settings.include_official
                    && let Some(map) = official_map
                {
                    pool.extend(map.values().cloned());
                }
                pool.extend(custom_pool.iter().cloned());
                pool.sort_by_key(|d| d.daily_theater_id);
                if !pool.is_empty() {
                    // Rotate cleanly at JST midnight (UTC+9) to match SIFAS daily theater dates.
                    let jst_day_num = (now_unix + 9 * 3600).div_euclid(86_400) as usize;
                    let idx = jst_day_num % pool.len();
                    return Some(pool.swap_remove(idx));
                }
            }
            DailyTheaterDisplayMode::Latest => {}
        }

        // Default / Latest (also graceful fallback when a Pinned ID is missing):
        if settings.prefer_custom_latest
            && let Some(latest_custom) = custom_pool.last()
        {
            return Some(latest_custom.clone());
        }
        if settings.include_official
            && let Some(map) = official_map
        {
            let latest_id = serverdata
                .latest_daily_theater_id
                .get(lang)
                .or_else(|| serverdata.latest_daily_theater_id.get("en"))
                .copied()
                .unwrap_or(0);
            if let Some(official) = map.get(&latest_id) {
                return Some(official.clone());
            }
            if let Some(official) = map.values().max_by_key(|d| d.daily_theater_id) {
                return Some(official.clone());
            }
        }
        custom_pool.last().cloned()
    }

    /// Returns the merged Archive list (official skits if `include_official` + all enabled custom skits),
    /// sorted ascending by `daily_theater_id`.
    pub fn merged_archive(&self, serverdata: &ServerData, lang: &str) -> Vec<DailyTheaterData> {
        let settings = self.get_settings().unwrap_or_default();
        let mut items: Vec<DailyTheaterData> = Vec::new();
        if settings.include_official
            && let Some(map) = Self::official_for_lang(serverdata, lang)
        {
            items.extend(map.values().cloned());
        }
        items.extend(self.enabled_custom_for_lang(lang));
        items.sort_by_key(|d| d.daily_theater_id);
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn sample_serverdata() -> ServerData {
        let mut sd = ServerData::default();
        let mut en_map = HashMap::new();
        for id in [1_000_001, 1_000_002, 1_001_244] {
            en_map.insert(
                id,
                DailyTheaterData {
                    lang: "en".to_string(),
                    daily_theater_id: id,
                    year: 2023,
                    month: 6,
                    day: 30,
                    title: format!("Official #{id}"),
                    detail_text: "<:th_ch0001/>Hello!<:dt_line_end/>".to_string(),
                    published_at: 1_688_050_800,
                    members: vec![1],
                },
            );
        }
        sd.daily_theaters.insert("en".to_string(), en_map);
        sd.latest_daily_theater_id
            .insert("en".to_string(), 1_001_244);
        sd
    }

    #[test]
    fn custom_skits_crud_rotation_pinning_and_archive_never_modify_official() {
        let store = CustomDailyTheaterStore::open_in_memory().unwrap();
        let sd = sample_serverdata();

        // Default with no custom skits -> returns official latest #1001244.
        let initial = store.resolve_today_skit(&sd, "en", 1_700_000_000).unwrap();
        assert_eq!(initial.daily_theater_id, 1_001_244);

        // Create custom skit -> allocated at 2,000,001 and extracts members from speaker tags.
        let created = store
            .create_skit(&CustomDailyTheaterInput {
                lang: "all".to_string(),
                year: 2026,
                month: 12,
                day: 2,
                title: "Private Server Opening".to_string(),
                detail_text: format!(
                    "{}{}",
                    format_daily_theater_line(Some(202), "Welcome everyone!"),
                    format_daily_theater_line(Some(210), "Glad to see you here.")
                ),
                enabled: true,
            })
            .unwrap();
        assert_eq!(created.daily_theater_id, CUSTOM_DAILY_THEATER_ID_START);
        assert_eq!(created.members, vec![202, 210]);

        // Latest mode prefers newest enabled custom skit.
        let latest = store.resolve_today_skit(&sd, "en", 1_700_000_000).unwrap();
        assert_eq!(latest.daily_theater_id, CUSTOM_DAILY_THEATER_ID_START);

        // Pinned mode can pin any official skit (e.g. #1000001).
        store
            .save_settings(DailyTheaterDisplayMode::Pinned, Some(1_000_001), true, true)
            .unwrap();
        let pinned = store.resolve_today_skit(&sd, "en", 1_700_000_000).unwrap();
        assert_eq!(pinned.daily_theater_id, 1_000_001);

        // RotateDaily mode changes skit on consecutive JST calendar days.
        store
            .save_settings(DailyTheaterDisplayMode::RotateDaily, None, true, true)
            .unwrap();
        let day_a = store.resolve_today_skit(&sd, "en", 1_700_000_000).unwrap();
        let day_b = store
            .resolve_today_skit(&sd, "en", 1_700_000_000 + 86_400)
            .unwrap();
        assert_ne!(day_a.daily_theater_id, day_b.daily_theater_id);

        // Merged archive contains official (3) + custom (1) = 4 skits without mutating ServerData.
        let archive = store.merged_archive(&sd, "en");
        assert_eq!(archive.len(), 4);
        assert_eq!(sd.daily_theaters["en"].len(), 3);

        // Guardrails refuse updating or deleting official IDs.
        assert!(store.delete_skit(1_001_244).is_err());

        // Deleting custom skit succeeds cleanly.
        assert!(store.delete_skit(created.daily_theater_id).unwrap());
        assert_eq!(store.merged_archive(&sd, "en").len(), 3);
    }
}
