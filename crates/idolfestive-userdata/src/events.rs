use crate::store::UserDataStore;
use anyhow::Result;
use chrono::Utc;
use idolfestive_core::enums::{
    EVENT_TYPE1_MARATHON, EVENT_TYPE1_MINING, INFO_TRIGGER_TYPE_EVENT_MARATHON_SHOW_RESULT,
    INFO_TRIGGER_TYPE_EVENT_MINING_SHOW_RESULT,
};
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::{Content, UserStatus};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const EVENT_ACTIVE_KV_NAMESPACE: &str = "event";
pub const EVENT_ACTIVE_KV_KEY: &str = "active";
pub const GACHA_CUSTOM_KV_NAMESPACE: &str = "gacha";
pub const GACHA_CUSTOM_KV_KEY: &str = "custom_banners";
pub const CUSTOM_GACHA_ID_BASE: i32 = 950_001;
pub const ALL_STARS_PASS_MASTER_ID: i32 = 13_001;
pub const ALL_STARS_PASS_MONTH_SECS: i64 = 30 * 86_400;
const SUBSCRIPTION_KV_NAMESPACE: &str = "subscription";
const SUBSCRIPTION_HISTORY_KV_KEY: &str = "history";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionHistory {
    pub start_date: i64,
    pub expire_date: i64,
    pub continue_count: i32,
    pub renewal_count: i32,
    #[serde(default)]
    pub admin_revoked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionSummary {
    pub active: bool,
    pub tier_name: String,
    pub continue_count: i32,
    pub start_date: i64,
    pub expire_date: i64,
    pub is_auto_renew: bool,
    pub subscription_coin: i32,
    pub veteran_bonuses_sent: usize,
}

impl SubscriptionSummary {
    pub fn has_membership_data(&self) -> bool {
        self.active || self.continue_count > 0 || self.start_date > 0 || self.expire_date > 0
    }

    pub fn from_model(model: &idolfestive_protocol::UserModel, now: i64) -> Self {
        Self::from_model_and_history(model, None, now)
    }

    pub fn from_model_and_history(
        model: &idolfestive_protocol::UserModel,
        history: Option<&SubscriptionHistory>,
        now: i64,
    ) -> Self {
        if let Some(sub) = model
            .user_subscription_status_by_id
            .get(&ALL_STARS_PASS_MASTER_ID)
        {
            let active = sub.expire_date > now;
            Self {
                active,
                tier_name: idolfestive_core::subscription_tier_name(sub.continue_count).to_string(),
                continue_count: sub.continue_count,
                start_date: sub.start_date,
                expire_date: sub.expire_date,
                is_auto_renew: sub.is_auto_renew,
                subscription_coin: model.user_status.subscription_coin,
                veteran_bonuses_sent: 0,
            }
        } else if let Some(hist) = history {
            Self {
                active: false,
                tier_name: if hist.continue_count > 0 {
                    idolfestive_core::subscription_tier_name(hist.continue_count).to_string()
                } else {
                    "None".to_string()
                },
                continue_count: hist.continue_count,
                start_date: hist.start_date,
                expire_date: hist.expire_date,
                is_auto_renew: false,
                subscription_coin: model.user_status.subscription_coin,
                veteran_bonuses_sent: 0,
            }
        } else {
            Self {
                active: false,
                tier_name: "None".to_string(),
                continue_count: 0,
                start_date: 0,
                expire_date: 0,
                is_auto_renew: false,
                subscription_coin: model.user_status.subscription_coin,
                veteran_bonuses_sent: 0,
            }
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventPhase {
    Scheduled,
    Live,
    Tally,
    Result,
    Ended,
}

impl EventPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Scheduled => "Scheduled",
            Self::Live => "Live",
            Self::Tally => "Tallying",
            Self::Result => "Results",
            Self::Ended => "Ended",
        }
    }
}

fn format_compact_duration(secs: i64) -> String {
    let secs = secs.max(0);
    if secs >= 86_400 {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3_600;
        if hours > 0 {
            format!("{}d {}h", days, hours)
        } else {
            format!("{}d", days)
        }
    } else if secs >= 3_600 {
        let hours = secs / 3_600;
        let mins = (secs % 3_600) / 60;
        if mins > 0 {
            format!("{}h {}m", hours, mins)
        } else {
            format!("{}h", hours)
        }
    } else if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        "< 1m".to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoltageRankingRecord {
    pub user_id: i32,
    pub live_difficulty_id: i32,
    pub voltage_point: i32,
    pub deck_detail_json: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveEventConfig {
    pub event_id: i32,
    pub event_type: i32,
    pub start_at: i64,
    pub expired_at: i64,
    pub result_at: i64,
    pub end_at: i64,
    /// When true, the server automatically exposes a time-limited Event Pick-Up Scouting banner
    /// featuring this event's official `is_gacha = 1` cards in `/gacha/fetchGachaMenu`.
    #[serde(default = "default_true")]
    pub enable_event_gacha: bool,
    /// Set to true once ranking rewards for this run have been delivered to player Present Boxes.
    #[serde(default)]
    pub rewards_distributed: bool,
    #[serde(default)]
    pub rewards_distributed_at: Option<i64>,
    #[serde(default)]
    pub rewards_distributed_count: usize,
}

impl ActiveEventConfig {
    pub fn phase_at(&self, now: i64) -> EventPhase {
        if now < self.start_at {
            EventPhase::Scheduled
        } else if now < self.expired_at {
            EventPhase::Live
        } else if now < self.result_at {
            EventPhase::Tally
        } else if now <= self.end_at {
            EventPhase::Result
        } else {
            EventPhase::Ended
        }
    }

    pub fn is_visible_at(&self, now: i64) -> bool {
        now >= self.start_at && now <= self.end_at
    }

    pub fn is_playable_at(&self, now: i64) -> bool {
        now >= self.start_at && now < self.expired_at
    }

    pub fn remaining_label_at(&self, now: i64) -> String {
        match self.phase_at(now) {
            EventPhase::Scheduled => {
                format!("Starts in {}", format_compact_duration(self.start_at - now))
            }
            EventPhase::Live => format!("{} left", format_compact_duration(self.expired_at - now)),
            EventPhase::Tally => format!(
                "Tallying ({})",
                format_compact_duration(self.result_at - now)
            ),
            EventPhase::Result => format!(
                "Results end in {}",
                format_compact_duration(self.end_at - now)
            ),
            EventPhase::Ended => "Ended".to_string(),
        }
    }

    /// Creates a new active event schedule starting immediately (`now - 60`) so clients
    /// see it active right away without clock-skew lag.
    pub fn start_now(event_id: i32, event_type: i32, live_secs: i64, result_secs: i64) -> Self {
        let now = Utc::now().timestamp();
        let start_at = now - 60;
        let expired_at = now + live_secs.max(60);
        let result_at = expired_at;
        let end_at = result_at + result_secs.max(300);
        Self {
            event_id,
            event_type,
            start_at,
            expired_at,
            result_at,
            end_at,
            enable_event_gacha: true,
            rewards_distributed: false,
            rewards_distributed_at: None,
            rewards_distributed_count: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventRewardPayoutSummary {
    pub event_id: i32,
    pub event_name: String,
    pub rewarded_users: usize,
    pub total_presents_sent: usize,
    pub already_distributed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomGachaBannerConfig {
    pub gacha_master_id: i32,
    pub title: String,
    /// Kind tag: `"pickup"`, `"fes"`, `"party"`, or `"custom"`.
    #[serde(default = "default_pickup_kind")]
    pub banner_kind: String,
    /// Verified `package_key = 'main'` texture key used for the right-hand Scouting list button.
    #[serde(default = "default_banner_asset")]
    pub banner_image_asset: String,
    pub featured_card_ids: Vec<i32>,
    pub start_at: i64,
    pub end_at: i64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_pickup_kind() -> String {
    "pickup".to_string()
}

fn default_banner_asset() -> String {
    "@_c".to_string()
}

impl CustomGachaBannerConfig {
    pub fn is_active_at(&self, now: i64) -> bool {
        self.enabled && now >= self.start_at && now <= self.end_at
    }

    pub fn remaining_label_at(&self, now: i64) -> String {
        if !self.enabled {
            "Paused".to_string()
        } else if now < self.start_at {
            format!("Starts in {}", format_compact_duration(self.start_at - now))
        } else if now <= self.end_at {
            format!("{} left", format_compact_duration(self.end_at - now))
        } else {
            "Expired".to_string()
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self.banner_kind.as_str() {
            "fes" => "Festival",
            "party" => "Party",
            "pickup" => "Pick-Up",
            _ => "Limited",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomGachaPreset {
    pub key: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub banner_kind: &'static str,
    pub banner_image_asset: &'static str,
    pub featured_card_ids: &'static [i32],
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct EventDuration {
    pub key: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub live_secs: i64,
    pub result_secs: i64,
}

pub const EVENT_DURATIONS: &[EventDuration] = &[
    EventDuration {
        key: "7d",
        label: "7 days",
        detail: "6d live, 20h results",
        live_secs: 6 * 86_400,
        result_secs: 20 * 3_600,
    },
    EventDuration {
        key: "3d",
        label: "3 days",
        detail: "72h live, 12h results",
        live_secs: 3 * 86_400,
        result_secs: 12 * 3_600,
    },
    EventDuration {
        key: "24h",
        label: "24 hours",
        detail: "22h live, 2h results",
        live_secs: 22 * 3_600,
        result_secs: 2 * 3_600,
    },
    EventDuration {
        key: "1h",
        label: "1 hour (test)",
        detail: "1h live, 1h results",
        live_secs: 3_600,
        result_secs: 3_600,
    },
    EventDuration {
        key: "30d",
        label: "30 days",
        detail: "29d live, 24h results",
        live_secs: 29 * 86_400,
        result_secs: 86_400,
    },
];

/// Official historical SIFAS Pick-Up & All-Stars Festival banner presets using verified
/// `package_key = 'main'` card art and ticket banner assets.
pub fn custom_gacha_presets() -> Vec<CustomGachaPreset> {
    vec![
        CustomGachaPreset {
            key: "pickup_twilight_demon",
            title: "Pick-Up Scouting: Twilight Demon",
            subtitle: "UR Yoshiko Tsushima (Twilight Demon) & SR Eli Ayase (Snow Halation)",
            banner_kind: "pickup",
            banner_image_asset: "@_c",
            featured_card_ids: &[301063001, 300022001],
        },
        CustomGachaPreset {
            key: "fes_setsuna_you_karin",
            title: "All-Stars Festival Vol. 1",
            subtitle: "Fes URs Setsuna Yuki (Scarlet Courage), You Watanabe & Karin Asaka",
            banner_kind: "fes",
            banner_image_asset: ">!G",
            featured_card_ids: &[202073001, 201053001, 202043001],
        },
        CustomGachaPreset {
            key: "fes_kotori_kanan_honoka",
            title: "All-Stars Festival Vol. 2",
            subtitle: "Fes URs Kotori Minami (Humming Angel), Kanan Matsuura & Honoka Kosaka",
            banner_kind: "fes",
            banner_image_asset: "<1F",
            featured_card_ids: &[200033001, 201033001, 200013001],
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventMiningMusicScore {
    pub live_id: i32,
    pub frame_no: i32,
    pub live_difficulty_id: i32,
    pub score: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventLeaderboardEntry {
    pub user_id: i32,
    pub player_name: String,
    pub player_rank: i32,
    pub event_point: i32,
    pub voltage_point: i32,
    pub read_story_number: i32,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserEventProgress {
    pub event_id: i32,
    pub user_id: i32,
    pub event_point: i32,
    pub read_story_number: i32,
    pub is_first_access: bool,
    pub is_new: bool,
    pub liked_cells: Vec<i32>,
    pub best_scores: Vec<EventMiningMusicScore>,
    pub trade_counts: HashMap<i32, i32>,
}

impl UserEventProgress {
    pub fn default_for(event_id: i32, user_id: i32) -> Self {
        Self {
            event_id,
            user_id,
            event_point: 0,
            read_story_number: 0,
            is_first_access: true,
            is_new: false,
            liked_cells: Vec::new(),
            best_scores: Vec::new(),
            trade_counts: HashMap::new(),
        }
    }

    pub fn voltage_total(&self) -> i32 {
        self.best_scores
            .iter()
            .fold(0i32, |acc, s| acc.saturating_add(s.score.max(0)))
    }
}

impl UserDataStore {
    pub(crate) fn init_rankings_and_events_schema(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS u_voltage_ranking (
                 user_id INTEGER NOT NULL,
                 live_difficulty_id INTEGER NOT NULL,
                 voltage_point INTEGER NOT NULL,
                 deck_detail_json TEXT NOT NULL,
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (user_id, live_difficulty_id)
             );
             CREATE INDEX IF NOT EXISTS idx_u_voltage_ranking_score
                 ON u_voltage_ranking (live_difficulty_id, voltage_point DESC, user_id ASC);

             CREATE TABLE IF NOT EXISTS u_event_user_progress (
                 event_id INTEGER NOT NULL,
                 user_id INTEGER NOT NULL,
                 event_point INTEGER NOT NULL DEFAULT 0,
                 voltage_point INTEGER NOT NULL DEFAULT 0,
                 read_story_number INTEGER NOT NULL DEFAULT 0,
                 is_first_access INTEGER NOT NULL DEFAULT 1,
                 is_new INTEGER NOT NULL DEFAULT 0,
                 liked_cells_json TEXT NOT NULL DEFAULT '[]',
                 best_scores_json TEXT NOT NULL DEFAULT '[]',
                 trade_counts_json TEXT NOT NULL DEFAULT '{}',
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (event_id, user_id)
             );
             CREATE INDEX IF NOT EXISTS idx_u_event_user_progress_ep
                 ON u_event_user_progress (event_id, event_point DESC, user_id ASC);
             CREATE INDEX IF NOT EXISTS idx_u_event_user_progress_vp
                 ON u_event_user_progress (event_id, voltage_point DESC, user_id ASC);",
        )?;
        Ok(())
    }

    /// Saves a song ranking high score + deck snapshot if higher than any existing record
    /// for `(user_id, live_difficulty_id)`. Returns `true` if inserted or improved.
    pub fn upsert_voltage_ranking(
        &self,
        user_id: i32,
        live_difficulty_id: i32,
        voltage_point: i32,
        deck_detail: &Value,
    ) -> Result<bool> {
        if user_id <= 0 || live_difficulty_id <= 0 || voltage_point <= 0 {
            return Ok(false);
        }
        let now = Utc::now().timestamp();
        let deck_json = serde_json::to_string(deck_detail)?;
        let conn = self.conn.lock();
        let existing: Option<i32> = conn
            .query_row(
                "SELECT voltage_point FROM u_voltage_ranking WHERE user_id = ?1 AND live_difficulty_id = ?2",
                params![user_id, live_difficulty_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(prev) = existing
            && prev >= voltage_point
        {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO u_voltage_ranking (user_id, live_difficulty_id, voltage_point, deck_detail_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(user_id, live_difficulty_id) DO UPDATE SET
                 voltage_point = excluded.voltage_point,
                 deck_detail_json = excluded.deck_detail_json,
                 updated_at = excluded.updated_at",
            params![user_id, live_difficulty_id, voltage_point, deck_json, now],
        )?;
        Ok(true)
    }

    pub fn list_voltage_rankings(
        &self,
        live_difficulty_id: i32,
        limit: usize,
    ) -> Result<Vec<VoltageRankingRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, live_difficulty_id, voltage_point, deck_detail_json, updated_at
             FROM u_voltage_ranking
             WHERE live_difficulty_id = ?1
             ORDER BY voltage_point DESC, user_id ASC
             LIMIT ?2",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map(params![live_difficulty_id, limit as i64], |row| {
            Ok(VoltageRankingRecord {
                user_id: row.get(0)?,
                live_difficulty_id: row.get(1)?,
                voltage_point: row.get(2)?,
                deck_detail_json: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_voltage_ranking(
        &self,
        live_difficulty_id: i32,
        user_id: i32,
    ) -> Result<Option<VoltageRankingRecord>> {
        let conn = self.conn.lock();
        let rec = conn
            .query_row(
                "SELECT user_id, live_difficulty_id, voltage_point, deck_detail_json, updated_at
                 FROM u_voltage_ranking
                 WHERE live_difficulty_id = ?1 AND user_id = ?2",
                params![live_difficulty_id, user_id],
                |row| {
                    Ok(VoltageRankingRecord {
                        user_id: row.get(0)?,
                        live_difficulty_id: row.get(1)?,
                        voltage_point: row.get(2)?,
                        deck_detail_json: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(rec)
    }

    pub fn get_active_event(&self) -> Result<Option<ActiveEventConfig>> {
        let Some(val) = self.get_kv(0, EVENT_ACTIVE_KV_NAMESPACE, EVENT_ACTIVE_KV_KEY)? else {
            return Ok(None);
        };
        if val.is_null() {
            return Ok(None);
        }
        let parsed: ActiveEventConfig = serde_json::from_value(val)?;
        Ok(Some(parsed))
    }

    pub fn set_active_event(&self, cfg: &ActiveEventConfig) -> Result<()> {
        let val = serde_json::to_value(cfg)?;
        self.set_kv(0, EVENT_ACTIVE_KV_NAMESPACE, EVENT_ACTIVE_KV_KEY, &val)
    }

    pub fn clear_active_event(&self) -> Result<()> {
        self.delete_kv(0, EVENT_ACTIVE_KV_NAMESPACE, EVENT_ACTIVE_KV_KEY)
    }

    pub fn get_or_init_event_progress(
        &self,
        event_id: i32,
        user_id: i32,
    ) -> Result<UserEventProgress> {
        let conn = self.conn.lock();
        let row: Option<(i32, i32, i32, i32, String, String, String)> = conn
            .query_row(
                "SELECT event_point, read_story_number, is_first_access, is_new,
                        liked_cells_json, best_scores_json, trade_counts_json
                 FROM u_event_user_progress
                 WHERE event_id = ?1 AND user_id = ?2",
                params![event_id, user_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;
        if let Some((ep, read_no, first, is_new, liked_s, scores_s, trades_s)) = row {
            Ok(UserEventProgress {
                event_id,
                user_id,
                event_point: ep,
                read_story_number: read_no,
                is_first_access: first != 0,
                is_new: is_new != 0,
                liked_cells: serde_json::from_str(&liked_s).unwrap_or_default(),
                best_scores: serde_json::from_str(&scores_s).unwrap_or_default(),
                trade_counts: serde_json::from_str(&trades_s).unwrap_or_default(),
            })
        } else {
            Ok(UserEventProgress::default_for(event_id, user_id))
        }
    }

    pub fn save_event_progress(&self, progress: &UserEventProgress) -> Result<()> {
        let now = Utc::now().timestamp();
        let liked_json = serde_json::to_string(&progress.liked_cells)?;
        let scores_json = serde_json::to_string(&progress.best_scores)?;
        let trades_json = serde_json::to_string(&progress.trade_counts)?;
        let voltage_total = progress.voltage_total();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_event_user_progress (
                 event_id, user_id, event_point, voltage_point, read_story_number,
                 is_first_access, is_new, liked_cells_json, best_scores_json, trade_counts_json, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(event_id, user_id) DO UPDATE SET
                 event_point = excluded.event_point,
                 voltage_point = excluded.voltage_point,
                 read_story_number = excluded.read_story_number,
                 is_first_access = excluded.is_first_access,
                 is_new = excluded.is_new,
                 liked_cells_json = excluded.liked_cells_json,
                 best_scores_json = excluded.best_scores_json,
                 trade_counts_json = excluded.trade_counts_json,
                 updated_at = excluded.updated_at",
            params![
                progress.event_id,
                progress.user_id,
                progress.event_point,
                voltage_total,
                progress.read_story_number,
                if progress.is_first_access { 1 } else { 0 },
                if progress.is_new { 1 } else { 0 },
                liked_json,
                scores_json,
                trades_json,
                now
            ],
        )?;
        Ok(())
    }

    pub fn list_event_point_rankings(
        &self,
        event_id: i32,
        limit: usize,
    ) -> Result<Vec<(i32, i32)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, event_point
             FROM u_event_user_progress
             WHERE event_id = ?1 AND event_point > 0
             ORDER BY event_point DESC, user_id ASC
             LIMIT ?2",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map(params![event_id, limit as i64], |row| {
            Ok((row.get::<_, i32>(0)?, row.get::<_, i32>(1)?))
        })? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_event_point_rankings_including_zero(
        &self,
        event_id: i32,
        limit: usize,
    ) -> Result<Vec<(i32, i32)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, event_point
             FROM u_event_user_progress
             WHERE event_id = ?1
             ORDER BY event_point DESC, user_id ASC
             LIMIT ?2",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map(params![event_id, limit as i64], |row| {
            Ok((row.get::<_, i32>(0)?, row.get::<_, i32>(1)?))
        })? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_event_voltage_rankings(
        &self,
        event_id: i32,
        limit: usize,
    ) -> Result<Vec<(i32, i32)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, voltage_point
             FROM u_event_user_progress
             WHERE event_id = ?1 AND voltage_point > 0
             ORDER BY voltage_point DESC, user_id ASC
             LIMIT ?2",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map(params![event_id, limit as i64], |row| {
            Ok((row.get::<_, i32>(0)?, row.get::<_, i32>(1)?))
        })? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_event_voltage_rankings_including_zero(
        &self,
        event_id: i32,
        limit: usize,
    ) -> Result<Vec<(i32, i32)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, voltage_point
             FROM u_event_user_progress
             WHERE event_id = ?1
             ORDER BY voltage_point DESC, user_id ASC
             LIMIT ?2",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map(params![event_id, limit as i64], |row| {
            Ok((row.get::<_, i32>(0)?, row.get::<_, i32>(1)?))
        })? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn count_event_participants(&self, event_id: i32) -> Result<usize> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM u_event_user_progress WHERE event_id = ?1",
            params![event_id],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    pub fn list_event_participant_counts_map(&self) -> Result<HashMap<i32, (usize, usize)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT event_id, COUNT(*), \
                    SUM(CASE WHEN event_point > 0 OR voltage_point > 0 THEN 1 ELSE 0 END) \
             FROM u_event_user_progress \
             GROUP BY event_id",
        )?;
        let mut out = HashMap::new();
        for r in stmt.query_map([], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<i64>>(2)?.unwrap_or(0),
            ))
        })? {
            let (eid, total, scored) = r?;
            out.insert(eid, (total.max(0) as usize, scored.max(0) as usize));
        }
        Ok(out)
    }

    pub fn list_event_leaderboard(
        &self,
        event_id: i32,
        sort_by_voltage: bool,
        limit: usize,
    ) -> Result<Vec<EventLeaderboardEntry>> {
        let order_clause = if sort_by_voltage {
            "p.voltage_point DESC, p.event_point DESC, p.user_id ASC"
        } else {
            "p.event_point DESC, p.voltage_point DESC, p.user_id ASC"
        };
        let sql = format!(
            "SELECT p.user_id, p.event_point, p.voltage_point, p.read_story_number, p.updated_at, u.status_json \
             FROM u_event_user_progress p \
             LEFT JOIN u_users u ON u.user_id = p.user_id \
             WHERE p.event_id = ?1 \
             ORDER BY {order_clause} \
             LIMIT ?2"
        );
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&sql)?;
        let mut out = Vec::new();
        for r in stmt.query_map(params![event_id, (limit.max(1)) as i64], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                row.get::<_, i32>(1)?,
                row.get::<_, i32>(2)?,
                row.get::<_, i32>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })? {
            let (user_id, event_point, voltage_point, read_story_number, updated_at, status_json) =
                r?;
            let (player_name, player_rank) = status_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<UserStatus>(s).ok())
                .map(|st| {
                    let name = if st.name.dot_under_text.trim().is_empty() {
                        format!("User #{user_id}")
                    } else {
                        st.name.dot_under_text
                    };
                    (name, st.rank.max(1))
                })
                .unwrap_or_else(|| (format!("User #{user_id}"), 1));
            out.push(EventLeaderboardEntry {
                user_id,
                player_name,
                player_rank,
                event_point,
                voltage_point,
                read_story_number,
                updated_at,
            });
        }
        Ok(out)
    }

    pub fn reset_event_progress(&self, event_id: i32) -> Result<usize> {
        let deleted = {
            let conn = self.conn.lock();
            conn.execute(
                "DELETE FROM u_event_user_progress WHERE event_id = ?1",
                params![event_id],
            )?
        };
        if let Some(mut active) = self.get_active_event()?
            && active.event_id == event_id
            && active.rewards_distributed
        {
            active.rewards_distributed = false;
            active.rewards_distributed_at = None;
            active.rewards_distributed_count = 0;
            self.set_active_event(&active)?;
        }
        Ok(deleted)
    }

    /// Distributes official ranking rewards (e.g. Event UR Honoka #400013001 for Secret Party!)
    /// to every ranked participant (`score > 0`) via their Present Box.
    ///
    /// Idempotent per active event run: once `active.rewards_distributed` is true, subsequent
    /// calls return `already_distributed = true` without sending duplicate rewards.
    /// Set `force_if_live = true` for manual admin payout before `result_at`.
    pub fn distribute_active_event_ranking_rewards(
        &self,
        locale: &LocaleContext,
        force_if_live: bool,
    ) -> Result<Option<EventRewardPayoutSummary>> {
        let Some(mut active) = self.get_active_event()? else {
            return Ok(None);
        };
        let now = Utc::now().timestamp();
        let event_name = locale.serverdata.events.event_name(
            active.event_id,
            &locale.language,
            &locale.dictionary,
        );

        if active.rewards_distributed {
            return Ok(Some(EventRewardPayoutSummary {
                event_id: active.event_id,
                event_name,
                rewarded_users: active.rewards_distributed_count,
                total_presents_sent: 0,
                already_distributed: true,
            }));
        }
        if !force_if_live && now < active.result_at {
            return Ok(None);
        }

        let mut rewarded_uids: HashSet<i32> = HashSet::new();
        let mut total_presents_sent = 0usize;

        let tier_for_rank =
            |tiers: &[idolfestive_gamedata::EventRankingRewardTier], rank: i32| -> Option<i32> {
                tiers
                    .iter()
                    .find(|t| rank >= t.upper_rank && t.lower_rank.is_none_or(|lo| rank <= lo))
                    .map(|t| t.reward_group_id)
            };

        match active.event_type {
            EVENT_TYPE1_MARATHON => {
                if let Some(def) = locale.serverdata.events.marathons.get(&active.event_id) {
                    let rankings = self.list_event_point_rankings(active.event_id, 100_000)?;
                    let mut prev_score = -1i32;
                    let mut rank = 0i32;
                    for (idx, (uid, score)) in rankings.into_iter().enumerate() {
                        if idx == 0 || score != prev_score {
                            rank = (idx + 1) as i32;
                            prev_score = score;
                        }
                        if let Some(group_id) = tier_for_rank(&def.ranking_rewards, rank)
                            && let Some(rows) = def.reward_groups.get(&group_id)
                        {
                            let items: Vec<Content> = rows
                                .iter()
                                .map(|c| Content {
                                    content_type: c.content_type,
                                    content_id: c.content_id,
                                    content_amount: c.content_amount,
                                })
                                .collect();
                            let title = format!("{} Ranking Reward (Rank #{})", event_name, rank);
                            total_presents_sent +=
                                self.add_presents_bulk(uid, &items, &title, 30)?;
                            rewarded_uids.insert(uid);
                        }
                    }
                }
            }
            EVENT_TYPE1_MINING => {
                if let Some(def) = locale.serverdata.events.minings.get(&active.event_id) {
                    let pt_rankings = self.list_event_point_rankings(active.event_id, 100_000)?;
                    let mut prev_score = -1i32;
                    let mut rank = 0i32;
                    for (idx, (uid, score)) in pt_rankings.into_iter().enumerate() {
                        if idx == 0 || score != prev_score {
                            rank = (idx + 1) as i32;
                            prev_score = score;
                        }
                        if let Some(group_id) = tier_for_rank(&def.point_ranking_rewards, rank)
                            && let Some(rows) = def.reward_groups.get(&group_id)
                        {
                            let items: Vec<Content> = rows
                                .iter()
                                .map(|c| Content {
                                    content_type: c.content_type,
                                    content_id: c.content_id,
                                    content_amount: c.content_amount,
                                })
                                .collect();
                            let title =
                                format!("{} Event Point Ranking (Rank #{})", event_name, rank);
                            total_presents_sent +=
                                self.add_presents_bulk(uid, &items, &title, 30)?;
                            rewarded_uids.insert(uid);
                        }
                    }

                    let vp_rankings = self.list_event_voltage_rankings(active.event_id, 100_000)?;
                    let mut prev_vp = -1i32;
                    let mut vp_rank = 0i32;
                    for (idx, (uid, score)) in vp_rankings.into_iter().enumerate() {
                        if idx == 0 || score != prev_vp {
                            vp_rank = (idx + 1) as i32;
                            prev_vp = score;
                        }
                        if let Some(group_id) = tier_for_rank(&def.voltage_ranking_rewards, vp_rank)
                            && let Some(rows) = def.reward_groups.get(&group_id)
                        {
                            let items: Vec<Content> = rows
                                .iter()
                                .map(|c| Content {
                                    content_type: c.content_type,
                                    content_id: c.content_id,
                                    content_amount: c.content_amount,
                                })
                                .collect();
                            let title =
                                format!("{} Voltage Ranking (Rank #{})", event_name, vp_rank);
                            total_presents_sent +=
                                self.add_presents_bulk(uid, &items, &title, 30)?;
                            rewarded_uids.insert(uid);
                        }
                    }
                }
            }
            _ => {}
        }

        let trigger_type = match active.event_type {
            EVENT_TYPE1_MARATHON => Some(INFO_TRIGGER_TYPE_EVENT_MARATHON_SHOW_RESULT),
            EVENT_TYPE1_MINING => Some(INFO_TRIGGER_TYPE_EVENT_MINING_SHOW_RESULT),
            _ => None,
        };
        if let Some(tt) = trigger_type {
            for &uid in &rewarded_uids {
                let _ = self.add_info_trigger_basic(
                    uid,
                    tt,
                    Some(active.end_at),
                    None,
                    Some(active.event_id),
                );
            }
        }

        let rewarded_users = rewarded_uids.len();
        active.rewards_distributed = true;
        active.rewards_distributed_at = Some(now);
        active.rewards_distributed_count = rewarded_users;
        self.set_active_event(&active)?;

        Ok(Some(EventRewardPayoutSummary {
            event_id: active.event_id,
            event_name,
            rewarded_users,
            total_presents_sent,
            already_distributed: false,
        }))
    }

    pub fn list_custom_gacha_banners(&self) -> Result<Vec<CustomGachaBannerConfig>> {
        let Some(val) = self.get_kv(0, GACHA_CUSTOM_KV_NAMESPACE, GACHA_CUSTOM_KV_KEY)? else {
            return Ok(Vec::new());
        };
        if val.is_null() {
            return Ok(Vec::new());
        }
        let parsed: Vec<CustomGachaBannerConfig> = serde_json::from_value(val).unwrap_or_default();
        Ok(parsed)
    }

    pub fn save_custom_gacha_banners(&self, banners: &[CustomGachaBannerConfig]) -> Result<()> {
        let val = serde_json::to_value(banners)?;
        self.set_kv(0, GACHA_CUSTOM_KV_NAMESPACE, GACHA_CUSTOM_KV_KEY, &val)
    }

    pub fn upsert_custom_gacha_banner(
        &self,
        mut banner: CustomGachaBannerConfig,
    ) -> Result<CustomGachaBannerConfig> {
        let mut all = self.list_custom_gacha_banners()?;
        if banner.gacha_master_id <= 0 {
            let next_id = all
                .iter()
                .map(|b| b.gacha_master_id)
                .max()
                .map(|m| m.max(CUSTOM_GACHA_ID_BASE - 1) + 1)
                .unwrap_or(CUSTOM_GACHA_ID_BASE);
            banner.gacha_master_id = next_id;
        }
        if let Some(existing) = all
            .iter_mut()
            .find(|b| b.gacha_master_id == banner.gacha_master_id)
        {
            *existing = banner.clone();
        } else {
            all.insert(0, banner.clone());
        }
        self.save_custom_gacha_banners(&all)?;
        Ok(banner)
    }

    pub fn toggle_custom_gacha_banner(&self, gacha_master_id: i32, enabled: bool) -> Result<bool> {
        let mut all = self.list_custom_gacha_banners()?;
        let mut found = false;
        for b in &mut all {
            if b.gacha_master_id == gacha_master_id {
                b.enabled = enabled;
                found = true;
            }
        }
        if found {
            self.save_custom_gacha_banners(&all)?;
        }
        Ok(found)
    }

    pub fn delete_custom_gacha_banner(&self, gacha_master_id: i32) -> Result<bool> {
        let mut all = self.list_custom_gacha_banners()?;
        let before = all.len();
        all.retain(|b| b.gacha_master_id != gacha_master_id);
        let changed = all.len() != before;
        if changed {
            self.save_custom_gacha_banners(&all)?;
        }
        Ok(changed)
    }

    pub fn get_subscription_history(&self, user_id: i32) -> Result<Option<SubscriptionHistory>> {
        let Some(val) = self.get_kv(
            user_id,
            SUBSCRIPTION_KV_NAMESPACE,
            SUBSCRIPTION_HISTORY_KV_KEY,
        )?
        else {
            return Ok(None);
        };
        Ok(serde_json::from_value(val).ok())
    }

    pub fn save_subscription_history(
        &self,
        user_id: i32,
        history: &SubscriptionHistory,
    ) -> Result<()> {
        let val = serde_json::to_value(history)?;
        self.set_kv(
            user_id,
            SUBSCRIPTION_KV_NAMESPACE,
            SUBSCRIPTION_HISTORY_KV_KEY,
            &val,
        )
    }

    /// Activates or extends an account's All Stars Pass by `months` (30 days each),
    /// preserving the account's original join date (`start_date`), setting `subscription_pass_id`
    /// to their real `user_id`, incrementing `continue_count` (Bronze -> Rainbow), and
    /// optionally delivering official `m_subscription_continue_reward` Veteran Bonuses to Present Box.
    pub fn extend_user_subscription_in_model(
        &self,
        locale: &LocaleContext,
        user_id: i32,
        model: &mut idolfestive_protocol::UserModel,
        months: i32,
        is_auto_renew: bool,
        deliver_veteran_bonuses: bool,
    ) -> Result<SubscriptionSummary> {
        let now = Utc::now().timestamp();
        let add_months = months.max(1);
        let existing = model
            .user_subscription_status_by_id
            .get(&ALL_STARS_PASS_MASTER_ID)
            .cloned();
        let history = self.get_subscription_history(user_id).ok().flatten();

        let old_continue = existing
            .as_ref()
            .map(|s| s.continue_count)
            .or_else(|| history.as_ref().map(|h| h.continue_count))
            .unwrap_or(0);
        let start_date = existing
            .as_ref()
            .filter(|s| s.start_date > 0)
            .map(|s| s.start_date)
            .or_else(|| {
                history
                    .as_ref()
                    .filter(|h| h.start_date > 0)
                    .map(|h| h.start_date)
            })
            .unwrap_or(now);
        let base_exp = existing
            .as_ref()
            .map(|s| s.expire_date.max(now))
            .unwrap_or(now);
        let new_exp = base_exp + (add_months as i64) * ALL_STARS_PASS_MONTH_SECS;
        let new_continue = old_continue.saturating_add(add_months);
        let new_renewal = existing
            .as_ref()
            .map(|s| s.renewal_count)
            .or_else(|| history.as_ref().map(|h| h.renewal_count))
            .unwrap_or(0)
            .saturating_add(add_months);

        let updated = idolfestive_protocol::UserSubscriptionStatus {
            subscription_master_id: ALL_STARS_PASS_MASTER_ID,
            start_date,
            expire_date: new_exp,
            platform_expire_date: new_exp,
            renewal_count: new_renewal,
            continue_count: new_continue,
            subscription_pass_id: user_id as i64,
            attach_id: String::new(),
            is_auto_renew,
            is_done_trial: true,
        };
        model
            .user_subscription_status_by_id
            .insert(ALL_STARS_PASS_MASTER_ID, updated);

        self.save_subscription_history(
            user_id,
            &SubscriptionHistory {
                start_date,
                expire_date: new_exp,
                continue_count: new_continue,
                renewal_count: new_renewal,
                admin_revoked: false,
            },
        )?;

        let mut veteran_bonuses_sent = 0usize;
        if deliver_veteran_bonuses {
            for m in (old_continue + 1)..=new_continue {
                if let Some(rows) = locale.masterdata.subscription_continue_rewards.get(&m) {
                    let items: Vec<Content> = rows
                        .iter()
                        .map(|c| Content {
                            content_type: c.content_type,
                            content_id: c.content_id,
                            content_amount: c.content_amount,
                        })
                        .collect();
                    let title = format!("All Stars Pass Veteran Bonus (Month {})", m);
                    veteran_bonuses_sent += self.add_presents_bulk(user_id, &items, &title, 30)?;
                }
            }
        }

        let mut summary = SubscriptionSummary::from_model(model, now);
        summary.veteran_bonuses_sent = veteran_bonuses_sent;
        Ok(summary)
    }

    pub fn grant_or_extend_subscription(
        &self,
        locale: &LocaleContext,
        user_id: i32,
        months: i32,
        is_auto_renew: bool,
        deliver_veteran_bonuses: bool,
    ) -> Result<SubscriptionSummary> {
        let Some((mut model, panels)) = self.load_user_model(user_id)? else {
            anyhow::bail!("user {} not found", user_id);
        };
        let summary = self.extend_user_subscription_in_model(
            locale,
            user_id,
            &mut model,
            months,
            is_auto_renew,
            deliver_veteran_bonuses,
        )?;
        self.save_user_model(user_id, &model, &panels)?;
        Ok(summary)
    }

    /// Sets an account's Membership Card directly to a specific `continue_count` (e.g. 1..=120)
    /// while preserving their active join date (`start_date`). Passing `0` (or negative) revokes
    /// and clears all pass state cleanly.
    pub fn set_user_subscription_months(
        &self,
        user_id: i32,
        months: i32,
        is_auto_renew: bool,
    ) -> Result<SubscriptionSummary> {
        if months <= 0 {
            return self.revoke_user_subscription(user_id);
        }
        let Some((mut model, panels)) = self.load_user_model(user_id)? else {
            anyhow::bail!("user {} not found", user_id);
        };
        let now = Utc::now().timestamp();
        let target_months = months.clamp(1, 120);
        let existing = model
            .user_subscription_status_by_id
            .get(&ALL_STARS_PASS_MASTER_ID)
            .cloned();
        let history = self.get_subscription_history(user_id).ok().flatten();
        let start_date = existing
            .as_ref()
            .filter(|s| s.start_date > 0)
            .map(|s| s.start_date)
            .or_else(|| {
                history
                    .as_ref()
                    .filter(|h| h.start_date > 0)
                    .map(|h| h.start_date)
            })
            .unwrap_or(now);
        let expire_date = existing
            .as_ref()
            .map(|s| s.expire_date)
            .filter(|&e| e > now)
            .unwrap_or(now + ALL_STARS_PASS_MONTH_SECS);
        let updated = idolfestive_protocol::UserSubscriptionStatus {
            subscription_master_id: ALL_STARS_PASS_MASTER_ID,
            start_date,
            expire_date,
            platform_expire_date: expire_date,
            renewal_count: target_months,
            continue_count: target_months,
            subscription_pass_id: user_id as i64,
            attach_id: String::new(),
            is_auto_renew,
            is_done_trial: true,
        };
        model
            .user_subscription_status_by_id
            .insert(ALL_STARS_PASS_MASTER_ID, updated);
        self.save_subscription_history(
            user_id,
            &SubscriptionHistory {
                start_date,
                expire_date,
                continue_count: target_months,
                renewal_count: target_months,
                admin_revoked: false,
            },
        )?;
        self.save_user_model(user_id, &model, &panels)?;
        Ok(SubscriptionSummary::from_model(&model, now))
    }

    /// Revokes and clears an account's All Stars Pass completely so Unity sees no active
    /// subscription (`user_subscription_status_by_id` removed) and all stored tier, month,
    /// join, expiry, and daily coin tracking state is reset to zero while keeping
    /// `admin_revoked = true` so `FreeAuto` mode does not silently re-activate it.
    pub fn revoke_user_subscription(&self, user_id: i32) -> Result<SubscriptionSummary> {
        let Some((mut model, panels)) = self.load_user_model(user_id)? else {
            anyhow::bail!("user {} not found", user_id);
        };
        let now = Utc::now().timestamp();
        model
            .user_subscription_status_by_id
            .map
            .shift_remove(&ALL_STARS_PASS_MASTER_ID);
        let hist = SubscriptionHistory {
            start_date: 0,
            expire_date: 0,
            continue_count: 0,
            renewal_count: 0,
            admin_revoked: true,
        };
        self.save_subscription_history(user_id, &hist)?;
        let _ = self.delete_kv(user_id, "subscription", "daily_coin_day");
        self.save_user_model(user_id, &model, &panels)?;
        Ok(SubscriptionSummary::from_model_and_history(
            &model,
            Some(&hist),
            now,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use idolfestive_protocol::{LocalizedText, UserModel};
    use std::path::Path;

    fn insert_user(store: &UserDataStore, uid: i32, name: &str, rank: i32) {
        let now = Utc::now().timestamp();
        let status = UserStatus {
            name: LocalizedText {
                dot_under_text: name.to_string(),
            },
            rank,
            ..Default::default()
        };
        let conn = store.conn.lock();
        conn.execute(
            "INSERT INTO u_users (user_id, status_json, model_json, love_panels_json, login_json, created_at, updated_at) \
             VALUES (?1, ?2, ?3, '[]', '{}', ?4, ?4)",
            params![
                uid,
                serde_json::to_string(&status).unwrap(),
                serde_json::to_string(&UserModel::default()).unwrap(),
                now
            ],
        )
        .unwrap();
    }

    #[test]
    fn event_leaderboard_sorts_points_vs_voltage_and_counts_scored() {
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory db");
        insert_user(&store, 1001, "Honoka", 42);
        insert_user(&store, 1002, "Maki", 88);
        insert_user(&store, 1003, "", 5);

        let mut p1 = UserEventProgress::default_for(30001, 1001);
        p1.event_point = 12_500;
        p1.best_scores.push(EventMiningMusicScore {
            live_id: 1,
            frame_no: 1,
            live_difficulty_id: 10,
            score: 90_000,
        });
        p1.read_story_number = 4;
        store.save_event_progress(&p1).unwrap();

        let mut p2 = UserEventProgress::default_for(30001, 1002);
        p2.event_point = 8_000;
        p2.best_scores.push(EventMiningMusicScore {
            live_id: 1,
            frame_no: 1,
            live_difficulty_id: 10,
            score: 240_000,
        });
        p2.read_story_number = 2;
        store.save_event_progress(&p2).unwrap();

        let p3 = UserEventProgress::default_for(30001, 1003);
        store.save_event_progress(&p3).unwrap();

        let mut p_other = UserEventProgress::default_for(31005, 1002);
        p_other.best_scores.push(EventMiningMusicScore {
            live_id: 2,
            frame_no: 1,
            live_difficulty_id: 20,
            score: 50_000,
        });
        store.save_event_progress(&p_other).unwrap();

        let counts = store.list_event_participant_counts_map().unwrap();
        assert_eq!(counts.get(&30001), Some(&(3, 2)));
        assert_eq!(counts.get(&31005), Some(&(1, 1)));

        let by_points = store.list_event_leaderboard(30001, false, 10).unwrap();
        assert_eq!(by_points.len(), 3);
        assert_eq!(by_points[0].user_id, 1001);
        assert_eq!(by_points[0].player_name, "Honoka");
        assert_eq!(by_points[0].player_rank, 42);
        assert_eq!(by_points[0].event_point, 12_500);
        assert_eq!(by_points[1].user_id, 1002);
        assert_eq!(by_points[2].user_id, 1003);
        assert_eq!(by_points[2].player_name, "User #1003");

        let by_voltage = store.list_event_leaderboard(30001, true, 10).unwrap();
        assert_eq!(by_voltage[0].user_id, 1002);
        assert_eq!(by_voltage[0].voltage_point, 240_000);
        assert_eq!(by_voltage[1].user_id, 1001);
    }
}
