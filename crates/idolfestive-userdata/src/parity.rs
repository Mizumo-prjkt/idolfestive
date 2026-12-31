use anyhow::Result;
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::store::{UserDataStore, UserPresentItem};
use std::sync::atomic::{AtomicI64, Ordering};

static LAST_TRIGGER_ID: AtomicI64 = AtomicI64::new(0);

fn next_unique_trigger_id() -> i64 {
    let now_ns = Utc::now().timestamp_nanos_opt().unwrap_or_else(|| Utc::now().timestamp_micros() * 1000);
    loop {
        let prev = LAST_TRIGGER_ID.load(Ordering::Relaxed);
        let next = if now_ns > prev { now_ns } else { prev + 1 };
        if LAST_TRIGGER_ID
            .compare_exchange_weak(prev, next, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok()
        {
            return next;
        }
    }
}

pub const FRIEND_REQUEST_STATUS_NONE: i32 = 1;
pub const FRIEND_REQUEST_STATUS_REQUESTING: i32 = 2;
pub const FRIEND_REQUEST_STATUS_FRIEND: i32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserFriendStatusRecord {
    pub user_id: i32,
    pub other_user_id: i32,
    pub request_status: i32,
    pub friend_approved_at: Option<i64>,
    pub is_request_pending: bool,
    pub is_new: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TowerCardUsedRecord {
    pub user_id: i32,
    pub tower_id: i32,
    pub card_master_id: i32,
    pub used_count: i32,
    pub recovered_count: i32,
    pub last_used_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeginnerChallengeCellRecord {
    pub cell_id: i32,
    pub progress: i32,
    pub is_reward_received: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserMemberGuildRecord {
    pub user_id: i32,
    pub member_guild_id: i32,
    pub member_master_id: i32,
    pub love_point: i32,
    pub voltage_point: i32,
    pub support_point: i32,
    pub total_point: i32,
    pub daily_support_point: i32,
    pub support_point_count_reset_at: i64,
    pub reward_claimed: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserLoginBonusRecord {
    pub login_bonus_id: i32,
    pub last_received_reward: i32,
    pub last_received_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPresentHistoryItem {
    pub history_id: i64,
    pub content_type: i32,
    pub content_id: i32,
    pub content_amount: i32,
    pub present_route_type: i32,
    pub present_route_id: Option<i32>,
    pub title: String,
    pub param_client: Option<String>,
    pub history_created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInfoTriggerBasicRecord {
    pub trigger_id: i64,
    pub user_id: i32,
    pub info_trigger_type: i32,
    pub limit_at: Option<i64>,
    pub description: Option<String>,
    pub param_int: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveDailyPlayRecord {
    pub live_daily_id: i32,
    pub day_key: String,
    pub play_count: i32,
    pub recovery_count: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteadyVoltageRankingRecord {
    pub user_id: i32,
    pub steady_voltage_ranking_master_id: i32,
    pub max_voltage: i32,
    pub updated_at: i64,
}

impl UserDataStore {
    pub(crate) fn init_parity_schema(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS u_friend_status (
                 user_id INTEGER NOT NULL,
                 other_user_id INTEGER NOT NULL,
                 request_status INTEGER NOT NULL DEFAULT 1,
                 friend_approved_at INTEGER NULL,
                 is_request_pending INTEGER NOT NULL DEFAULT 0,
                 is_new INTEGER NOT NULL DEFAULT 0,
                 updated_at INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, other_user_id)
             );

             CREATE INDEX IF NOT EXISTS idx_u_friend_status_user
                 ON u_friend_status (user_id, request_status);

             CREATE TABLE IF NOT EXISTS u_live_partner_card (
                 user_id INTEGER NOT NULL,
                 category INTEGER NOT NULL,
                 card_master_id INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, category)
             );

             CREATE TABLE IF NOT EXISTS u_tower_card_used_count (
                 user_id INTEGER NOT NULL,
                 tower_id INTEGER NOT NULL,
                 card_master_id INTEGER NOT NULL,
                 used_count INTEGER NOT NULL DEFAULT 0,
                 recovered_count INTEGER NOT NULL DEFAULT 0,
                 last_used_at INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, tower_id, card_master_id)
             );

             CREATE TABLE IF NOT EXISTS u_tower_voltage_ranking_score (
                 user_id INTEGER NOT NULL,
                 tower_id INTEGER NOT NULL,
                 floor_no INTEGER NOT NULL,
                 voltage INTEGER NOT NULL DEFAULT 0,
                 updated_at INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, tower_id, floor_no)
             );

             CREATE INDEX IF NOT EXISTS idx_u_tower_voltage_tower
                 ON u_tower_voltage_ranking_score (tower_id, user_id);

             CREATE TABLE IF NOT EXISTS u_beginner_challenge_cell (
                 user_id INTEGER NOT NULL,
                 cell_id INTEGER NOT NULL,
                 progress INTEGER NOT NULL DEFAULT 0,
                 is_reward_received INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, cell_id)
             );

             CREATE TABLE IF NOT EXISTS u_member_guild_progress (
                 user_id INTEGER NOT NULL,
                 member_guild_id INTEGER NOT NULL,
                 member_master_id INTEGER NOT NULL,
                 love_point INTEGER NOT NULL DEFAULT 0,
                 voltage_point INTEGER NOT NULL DEFAULT 0,
                 support_point INTEGER NOT NULL DEFAULT 0,
                 total_point INTEGER NOT NULL DEFAULT 0,
                 daily_support_point INTEGER NOT NULL DEFAULT 0,
                 support_point_count_reset_at INTEGER NOT NULL DEFAULT 0,
                 reward_claimed INTEGER NOT NULL DEFAULT 0,
                 updated_at INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, member_guild_id)
             );

             CREATE INDEX IF NOT EXISTS idx_u_member_guild_ranking
                 ON u_member_guild_progress (member_guild_id, member_master_id, total_point DESC);

             CREATE TABLE IF NOT EXISTS u_member_guild_daily_coop (
                 member_guild_id INTEGER NOT NULL,
                 member_master_id INTEGER NOT NULL,
                 day_key TEXT NOT NULL,
                 total_point INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (member_guild_id, member_master_id, day_key)
             );

             CREATE TABLE IF NOT EXISTS u_login_bonus (
                 user_id INTEGER NOT NULL,
                 login_bonus_id INTEGER NOT NULL,
                 last_received_reward INTEGER NOT NULL DEFAULT -1,
                 last_received_at INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, login_bonus_id)
             );

             CREATE TABLE IF NOT EXISTS u_present_history_item (
                 history_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 user_id INTEGER NOT NULL,
                 content_type INTEGER NOT NULL,
                 content_id INTEGER NOT NULL,
                 content_amount INTEGER NOT NULL,
                 present_route_type INTEGER NOT NULL DEFAULT 2,
                 present_route_id INTEGER NULL,
                 title TEXT NOT NULL DEFAULT '',
                 param_client TEXT NULL,
                 history_created_at INTEGER NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_u_present_history_user
                 ON u_present_history_item (user_id, history_created_at DESC, history_id DESC);

             CREATE TABLE IF NOT EXISTS u_info_trigger_basic (
                 trigger_id INTEGER PRIMARY KEY,
                 user_id INTEGER NOT NULL,
                 info_trigger_type INTEGER NOT NULL,
                 limit_at INTEGER NULL,
                 description TEXT NULL,
                 param_int INTEGER NULL
             );

             CREATE INDEX IF NOT EXISTS idx_u_info_trigger_basic_user
                 ON u_info_trigger_basic (user_id, info_trigger_type, param_int);

             CREATE TABLE IF NOT EXISTS u_live_daily_play (
                 user_id INTEGER NOT NULL,
                 live_daily_id INTEGER NOT NULL,
                 day_key TEXT NOT NULL,
                 play_count INTEGER NOT NULL DEFAULT 0,
                 recovery_count INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, live_daily_id, day_key)
             );

             CREATE TABLE IF NOT EXISTS u_steady_voltage_ranking (
                 user_id INTEGER NOT NULL,
                 steady_voltage_ranking_master_id INTEGER NOT NULL,
                 max_voltage INTEGER NOT NULL DEFAULT 0,
                 updated_at INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (user_id, steady_voltage_ranking_master_id)
             );

             CREATE INDEX IF NOT EXISTS idx_u_steady_voltage_ranking_score
                 ON u_steady_voltage_ranking (steady_voltage_ranking_master_id, max_voltage DESC, user_id ASC);",
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Friends & Live Partners
    // -------------------------------------------------------------------------

    pub fn list_friend_statuses(&self, user_id: i32) -> Result<Vec<UserFriendStatusRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, other_user_id, request_status, friend_approved_at, is_request_pending, is_new \
             FROM u_friend_status WHERE user_id = ?1 ORDER BY updated_at DESC, other_user_id ASC",
        )?;
        let rows = stmt
            .query_map([user_id], |r| {
                Ok(UserFriendStatusRecord {
                    user_id: r.get(0)?,
                    other_user_id: r.get(1)?,
                    request_status: r.get(2)?,
                    friend_approved_at: r.get(3)?,
                    is_request_pending: r.get::<_, i32>(4)? != 0,
                    is_new: r.get::<_, i32>(5)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_friend_status(
        &self,
        user_id: i32,
        other_user_id: i32,
    ) -> Result<Option<UserFriendStatusRecord>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT user_id, other_user_id, request_status, friend_approved_at, is_request_pending, is_new \
                 FROM u_friend_status WHERE user_id = ?1 AND other_user_id = ?2",
                params![user_id, other_user_id],
                |r| {
                    Ok(UserFriendStatusRecord {
                        user_id: r.get(0)?,
                        other_user_id: r.get(1)?,
                        request_status: r.get(2)?,
                        friend_approved_at: r.get(3)?,
                        is_request_pending: r.get::<_, i32>(4)? != 0,
                        is_new: r.get::<_, i32>(5)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn upsert_friend_status(&self, rec: &UserFriendStatusRecord) -> Result<()> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_friend_status \
                 (user_id, other_user_id, request_status, friend_approved_at, is_request_pending, is_new, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(user_id, other_user_id) DO UPDATE SET \
                 request_status = excluded.request_status, \
                 friend_approved_at = excluded.friend_approved_at, \
                 is_request_pending = excluded.is_request_pending, \
                 is_new = excluded.is_new, \
                 updated_at = excluded.updated_at",
            params![
                rec.user_id,
                rec.other_user_id,
                rec.request_status,
                rec.friend_approved_at,
                i32::from(rec.is_request_pending),
                i32::from(rec.is_new),
                now,
            ],
        )?;
        Ok(())
    }

    pub fn mark_friends_seen(&self, user_id: i32) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE u_friend_status SET is_new = 0 WHERE user_id = ?1 AND is_new != 0",
            [user_id],
        )?;
        Ok(())
    }

    pub fn remove_friend_connection(&self, user_id: i32, other_user_id: i32) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM u_friend_status \
             WHERE (user_id = ?1 AND other_user_id = ?2) OR (user_id = ?2 AND other_user_id = ?1)",
            params![user_id, other_user_id],
        )?;
        Ok(())
    }

    pub fn list_friend_user_ids(&self, user_id: i32) -> Result<Vec<i32>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT other_user_id FROM u_friend_status \
             WHERE user_id = ?1 AND request_status = ?2 ORDER BY other_user_id ASC",
        )?;
        let rows = stmt
            .query_map(params![user_id, FRIEND_REQUEST_STATUS_FRIEND], |r| {
                r.get::<_, i32>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn is_friend(&self, user_id: i32, other_user_id: i32) -> Result<bool> {
        let conn = self.conn.lock();
        let ok: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM u_friend_status \
             WHERE user_id = ?1 AND other_user_id = ?2 AND request_status = ?3)",
            params![user_id, other_user_id, FRIEND_REQUEST_STATUS_FRIEND],
            |r| r.get(0),
        )?;
        Ok(ok)
    }

    pub fn count_friends(&self, user_id: i32) -> Result<i32> {
        let conn = self.conn.lock();
        let c: i64 = conn.query_row(
            "SELECT COUNT(*) FROM u_friend_status WHERE user_id = ?1 AND request_status = ?2",
            params![user_id, FRIEND_REQUEST_STATUS_FRIEND],
            |r| r.get(0),
        )?;
        Ok(c as i32)
    }

    pub fn count_outgoing_friend_requests(&self, user_id: i32) -> Result<i32> {
        let conn = self.conn.lock();
        let c: i64 = conn.query_row(
            "SELECT COUNT(*) FROM u_friend_status \
             WHERE user_id = ?1 AND request_status = ?2 AND is_request_pending = 0",
            params![user_id, FRIEND_REQUEST_STATUS_REQUESTING],
            |r| r.get(0),
        )?;
        Ok(c as i32)
    }

    pub fn count_incoming_friend_requests(&self, user_id: i32) -> Result<i32> {
        let conn = self.conn.lock();
        let c: i64 = conn.query_row(
            "SELECT COUNT(*) FROM u_friend_status \
             WHERE user_id = ?1 AND request_status = ?2 AND is_request_pending = 1",
            params![user_id, FRIEND_REQUEST_STATUS_REQUESTING],
            |r| r.get(0),
        )?;
        Ok(c as i32)
    }

    pub fn list_recommended_user_ids(&self, user_id: i32, limit: i64) -> Result<Vec<i32>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT u.user_id FROM u_users u \
             WHERE u.user_id != ?1 \
               AND NOT EXISTS(SELECT 1 FROM u_friend_status f \
                              WHERE f.user_id = ?1 AND f.other_user_id = u.user_id) \
             ORDER BY u.updated_at DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![user_id, limit.clamp(1, 50)], |r| r.get::<_, i32>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_live_partner_cards(&self, user_id: i32) -> Result<HashMap<i32, i32>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT category, card_master_id FROM u_live_partner_card WHERE user_id = ?1",
        )?;
        let mut out = HashMap::new();
        for row in stmt.query_map([user_id], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
            let (cat, cid) = row?;
            out.insert(cat, cid);
        }
        Ok(out)
    }

    pub fn set_live_partner_card(
        &self,
        user_id: i32,
        category: i32,
        card_master_id: i32,
    ) -> Result<()> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_live_partner_card (user_id, category, card_master_id, updated_at) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(user_id, category) DO UPDATE SET \
                 card_master_id = excluded.card_master_id, \
                 updated_at = excluded.updated_at",
            params![user_id, category, card_master_id, now],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Dream Live Parade / Tower
    // -------------------------------------------------------------------------

    pub fn get_tower_card_used(
        &self,
        user_id: i32,
        tower_id: i32,
        card_master_id: i32,
    ) -> Result<TowerCardUsedRecord> {
        let conn = self.conn.lock();
        let found = conn
            .query_row(
                "SELECT user_id, tower_id, card_master_id, used_count, recovered_count, last_used_at \
                 FROM u_tower_card_used_count \
                 WHERE user_id = ?1 AND tower_id = ?2 AND card_master_id = ?3",
                params![user_id, tower_id, card_master_id],
                |r| {
                    Ok(TowerCardUsedRecord {
                        user_id: r.get(0)?,
                        tower_id: r.get(1)?,
                        card_master_id: r.get(2)?,
                        used_count: r.get(3)?,
                        recovered_count: r.get(4)?,
                        last_used_at: r.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(found.unwrap_or(TowerCardUsedRecord {
            user_id,
            tower_id,
            card_master_id,
            used_count: 0,
            recovered_count: 0,
            last_used_at: 0,
        }))
    }

    pub fn list_tower_card_used(
        &self,
        user_id: i32,
        tower_id: i32,
    ) -> Result<Vec<TowerCardUsedRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, tower_id, card_master_id, used_count, recovered_count, last_used_at \
             FROM u_tower_card_used_count WHERE user_id = ?1 AND tower_id = ?2 \
             ORDER BY card_master_id ASC",
        )?;
        let rows = stmt
            .query_map(params![user_id, tower_id], |r| {
                Ok(TowerCardUsedRecord {
                    user_id: r.get(0)?,
                    tower_id: r.get(1)?,
                    card_master_id: r.get(2)?,
                    used_count: r.get(3)?,
                    recovered_count: r.get(4)?,
                    last_used_at: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_tower_card_used(&self, rec: &TowerCardUsedRecord) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_tower_card_used_count \
                 (user_id, tower_id, card_master_id, used_count, recovered_count, last_used_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(user_id, tower_id, card_master_id) DO UPDATE SET \
                 used_count = excluded.used_count, \
                 recovered_count = excluded.recovered_count, \
                 last_used_at = excluded.last_used_at",
            params![
                rec.user_id,
                rec.tower_id,
                rec.card_master_id,
                rec.used_count,
                rec.recovered_count,
                rec.last_used_at,
            ],
        )?;
        Ok(())
    }

    pub fn reset_all_tower_card_used(
        &self,
        user_id: i32,
        tower_id: i32,
    ) -> Result<Vec<TowerCardUsedRecord>> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE u_tower_card_used_count \
                 SET used_count = 0, recovered_count = 0 \
                 WHERE user_id = ?1 AND tower_id = ?2",
                params![user_id, tower_id],
            )?;
        }
        self.list_tower_card_used(user_id, tower_id)
    }

    pub fn get_tower_floor_voltage(
        &self,
        user_id: i32,
        tower_id: i32,
        floor_no: i32,
    ) -> Result<i32> {
        let conn = self.conn.lock();
        let v = conn
            .query_row(
                "SELECT voltage FROM u_tower_voltage_ranking_score \
                 WHERE user_id = ?1 AND tower_id = ?2 AND floor_no = ?3",
                params![user_id, tower_id, floor_no],
                |r| r.get::<_, i32>(0),
            )
            .optional()?;
        Ok(v.unwrap_or(0))
    }

    pub fn list_tower_floor_voltages(
        &self,
        user_id: i32,
        tower_id: i32,
    ) -> Result<Vec<(i32, i32)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT floor_no, voltage FROM u_tower_voltage_ranking_score \
             WHERE user_id = ?1 AND tower_id = ?2 ORDER BY floor_no ASC",
        )?;
        let rows = stmt
            .query_map(params![user_id, tower_id], |r| {
                Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_tower_floor_voltage(
        &self,
        user_id: i32,
        tower_id: i32,
        floor_no: i32,
        voltage: i32,
    ) -> Result<()> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_tower_voltage_ranking_score (user_id, tower_id, floor_no, voltage, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(user_id, tower_id, floor_no) DO UPDATE SET \
                 voltage = MAX(u_tower_voltage_ranking_score.voltage, excluded.voltage), \
                 updated_at = excluded.updated_at",
            params![user_id, tower_id, floor_no, voltage, now],
        )?;
        Ok(())
    }

    pub fn list_tower_voltage_rankings(
        &self,
        tower_id: i32,
        limit: i64,
    ) -> Result<Vec<(i32, i64)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, SUM(voltage) AS total_v \
             FROM u_tower_voltage_ranking_score \
             WHERE tower_id = ?1 \
             GROUP BY user_id \
             HAVING total_v > 0 \
             ORDER BY total_v DESC, user_id ASC \
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![tower_id, limit.clamp(1, 500)], |r| {
                Ok((r.get::<_, i32>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -------------------------------------------------------------------------
    // Beginner Challenges
    // -------------------------------------------------------------------------

    pub fn list_beginner_challenge_cells(
        &self,
        user_id: i32,
    ) -> Result<HashMap<i32, BeginnerChallengeCellRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT cell_id, progress, is_reward_received \
             FROM u_beginner_challenge_cell WHERE user_id = ?1",
        )?;
        let mut out = HashMap::new();
        for row in stmt.query_map([user_id], |r| {
            Ok(BeginnerChallengeCellRecord {
                cell_id: r.get(0)?,
                progress: r.get(1)?,
                is_reward_received: r.get::<_, i32>(2)? != 0,
            })
        })? {
            let rec = row?;
            out.insert(rec.cell_id, rec);
        }
        Ok(out)
    }

    pub fn upsert_beginner_challenge_cell(
        &self,
        user_id: i32,
        cell: &BeginnerChallengeCellRecord,
    ) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_beginner_challenge_cell (user_id, cell_id, progress, is_reward_received) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(user_id, cell_id) DO UPDATE SET \
                 progress = excluded.progress, \
                 is_reward_received = excluded.is_reward_received",
            params![
                user_id,
                cell.cell_id,
                cell.progress,
                i32::from(cell.is_reward_received),
            ],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // School Idol Channels / Member Guild
    // -------------------------------------------------------------------------

    pub fn get_user_member_guild(
        &self,
        user_id: i32,
        member_guild_id: i32,
    ) -> Result<Option<UserMemberGuildRecord>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT user_id, member_guild_id, member_master_id, love_point, voltage_point, \
                        support_point, total_point, daily_support_point, support_point_count_reset_at, \
                        reward_claimed, updated_at \
                 FROM u_member_guild_progress \
                 WHERE user_id = ?1 AND member_guild_id = ?2",
                params![user_id, member_guild_id],
                |r| {
                    Ok(UserMemberGuildRecord {
                        user_id: r.get(0)?,
                        member_guild_id: r.get(1)?,
                        member_master_id: r.get(2)?,
                        love_point: r.get(3)?,
                        voltage_point: r.get(4)?,
                        support_point: r.get(5)?,
                        total_point: r.get(6)?,
                        daily_support_point: r.get(7)?,
                        support_point_count_reset_at: r.get(8)?,
                        reward_claimed: r.get::<_, i32>(9)? != 0,
                        updated_at: r.get(10)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn upsert_user_member_guild(&self, rec: &UserMemberGuildRecord) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_member_guild_progress \
                 (user_id, member_guild_id, member_master_id, love_point, voltage_point, \
                  support_point, total_point, daily_support_point, support_point_count_reset_at, \
                  reward_claimed, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
             ON CONFLICT(user_id, member_guild_id) DO UPDATE SET \
                 member_master_id = excluded.member_master_id, \
                 love_point = excluded.love_point, \
                 voltage_point = excluded.voltage_point, \
                 support_point = excluded.support_point, \
                 total_point = excluded.total_point, \
                 daily_support_point = excluded.daily_support_point, \
                 support_point_count_reset_at = excluded.support_point_count_reset_at, \
                 reward_claimed = excluded.reward_claimed, \
                 updated_at = excluded.updated_at",
            params![
                rec.user_id,
                rec.member_guild_id,
                rec.member_master_id,
                rec.love_point,
                rec.voltage_point,
                rec.support_point,
                rec.total_point,
                rec.daily_support_point,
                rec.support_point_count_reset_at,
                i32::from(rec.reward_claimed),
                rec.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_member_guild_channel_totals(
        &self,
        member_guild_id: i32,
        join_condition_point: i32,
        join_condition_rank: i32,
    ) -> Result<HashMap<i32, i32>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT member_master_id, total_point FROM u_member_guild_progress \
             WHERE member_guild_id = ?1 AND total_point >= ?2 \
             ORDER BY member_master_id ASC, total_point DESC",
        )?;
        let mut by_member: HashMap<i32, Vec<i64>> = HashMap::new();
        for row in stmt.query_map(params![member_guild_id, join_condition_point], |r| {
            Ok((r.get::<_, i32>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (mid, pts) = row?;
            by_member.entry(mid).or_default().push(pts);
        }
        let divisor = join_condition_rank.max(1) as i64;
        let limit = join_condition_rank.max(1) as usize;
        let mut out = HashMap::new();
        for (mid, pts) in by_member {
            let sum: i64 = pts.into_iter().take(limit).sum();
            let avg = (sum / divisor).min(i32::MAX as i64) as i32;
            out.insert(mid, avg);
        }
        Ok(out)
    }

    pub fn list_member_guild_user_rankings(
        &self,
        member_guild_id: i32,
        member_master_id: i32,
        limit: i64,
    ) -> Result<Vec<(i32, i32)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, total_point FROM u_member_guild_progress \
             WHERE member_guild_id = ?1 AND member_master_id = ?2 AND total_point > 0 \
             ORDER BY total_point DESC, user_id ASC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![member_guild_id, member_master_id, limit.clamp(1, 200)], |r| {
                Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_user_member_guild_rank(
        &self,
        member_guild_id: i32,
        member_master_id: i32,
        total_point: i32,
        rank_limit: i32,
    ) -> Result<i32> {
        if total_point <= 0 {
            return Ok(0);
        }
        let conn = self.conn.lock();
        let higher: i64 = conn.query_row(
            "SELECT COUNT(*) FROM u_member_guild_progress \
             WHERE member_guild_id = ?1 AND member_master_id = ?2 AND total_point > ?3",
            params![member_guild_id, member_master_id, total_point],
            |r| r.get(0),
        )?;
        let rank = (higher + 1) as i32;
        if rank_limit > 0 && rank > rank_limit {
            Ok(0)
        } else {
            Ok(rank)
        }
    }

    pub fn add_member_guild_daily_coop(
        &self,
        member_guild_id: i32,
        member_master_id: i32,
        day_key: &str,
        delta: i32,
    ) -> Result<i32> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_member_guild_daily_coop (member_guild_id, member_master_id, day_key, total_point) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(member_guild_id, member_master_id, day_key) DO UPDATE SET \
                 total_point = u_member_guild_daily_coop.total_point + excluded.total_point",
            params![member_guild_id, member_master_id, day_key, delta.max(0)],
        )?;
        let total: i32 = conn.query_row(
            "SELECT total_point FROM u_member_guild_daily_coop \
             WHERE member_guild_id = ?1 AND member_master_id = ?2 AND day_key = ?3",
            params![member_guild_id, member_master_id, day_key],
            |r| r.get(0),
        )?;
        Ok(total)
    }

    pub fn get_member_guild_daily_coop(
        &self,
        member_guild_id: i32,
        member_master_id: i32,
        day_key: &str,
    ) -> Result<i32> {
        let conn = self.conn.lock();
        let total = conn
            .query_row(
                "SELECT total_point FROM u_member_guild_daily_coop \
                 WHERE member_guild_id = ?1 AND member_master_id = ?2 AND day_key = ?3",
                params![member_guild_id, member_master_id, day_key],
                |r| r.get::<_, i32>(0),
            )
            .optional()?;
        Ok(total.unwrap_or(0))
    }

    // -------------------------------------------------------------------------
    // Login Bonus Campaigns (`u_login_bonus`)
    // -------------------------------------------------------------------------

    pub fn get_user_login_bonus(
        &self,
        user_id: i32,
        login_bonus_id: i32,
    ) -> Result<UserLoginBonusRecord> {
        let conn = self.conn.lock();
        let rec = conn
            .query_row(
                "SELECT last_received_reward, last_received_at \
                 FROM u_login_bonus WHERE user_id = ?1 AND login_bonus_id = ?2",
                params![user_id, login_bonus_id],
                |r| {
                    Ok(UserLoginBonusRecord {
                        login_bonus_id,
                        last_received_reward: r.get(0)?,
                        last_received_at: r.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(rec.unwrap_or(UserLoginBonusRecord {
            login_bonus_id,
            last_received_reward: -1,
            last_received_at: 0,
        }))
    }

    pub fn upsert_user_login_bonus(
        &self,
        user_id: i32,
        rec: &UserLoginBonusRecord,
    ) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_login_bonus (user_id, login_bonus_id, last_received_reward, last_received_at) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(user_id, login_bonus_id) DO UPDATE SET \
                 last_received_reward = excluded.last_received_reward, \
                 last_received_at = excluded.last_received_at",
            params![
                user_id,
                rec.login_bonus_id,
                rec.last_received_reward,
                rec.last_received_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_user_login_bonuses(&self, user_id: i32) -> Result<Vec<UserLoginBonusRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT login_bonus_id, last_received_reward, last_received_at \
             FROM u_login_bonus WHERE user_id = ?1 ORDER BY login_bonus_id ASC",
        )?;
        let rows = stmt
            .query_map([user_id], |r| {
                Ok(UserLoginBonusRecord {
                    login_bonus_id: r.get(0)?,
                    last_received_reward: r.get(1)?,
                    last_received_at: r.get(2)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -------------------------------------------------------------------------
    // Present Box History (`u_present_history_item`)
    // -------------------------------------------------------------------------

    pub fn record_present_history(
        &self,
        user_id: i32,
        items: &[UserPresentItem],
        present_route_type: i32,
    ) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let now = Utc::now().timestamp();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO u_present_history_item \
                 (user_id, content_type, content_id, content_amount, present_route_type, present_route_id, title, param_client, history_created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, NULL, ?7)",
            )?;
            for p in items {
                stmt.execute(params![
                    user_id,
                    p.content_type,
                    p.content_id,
                    p.content_amount,
                    present_route_type,
                    p.title,
                    now,
                ])?;
            }
        }
        // Keep the newest 200 history rows per user (matching Go PresentsPerPageCount).
        tx.execute(
            "DELETE FROM u_present_history_item \
             WHERE user_id = ?1 AND history_id NOT IN ( \
                 SELECT history_id FROM u_present_history_item \
                 WHERE user_id = ?1 \
                 ORDER BY history_created_at DESC, history_id DESC \
                 LIMIT 200 \
             )",
            [user_id],
        )?;
        tx.commit()?;
        Ok(items.len())
    }

    pub fn list_present_history(
        &self,
        user_id: i32,
        limit: usize,
    ) -> Result<Vec<UserPresentHistoryItem>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT history_id, content_type, content_id, content_amount, \
                    present_route_type, present_route_id, title, param_client, history_created_at \
             FROM u_present_history_item \
             WHERE user_id = ?1 \
             ORDER BY history_created_at DESC, history_id DESC \
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![user_id, limit.clamp(1, 500) as i64], |r| {
                Ok(UserPresentHistoryItem {
                    history_id: r.get(0)?,
                    content_type: r.get(1)?,
                    content_id: r.get(2)?,
                    content_amount: r.get(3)?,
                    present_route_type: r.get(4)?,
                    present_route_id: r.get(5)?,
                    title: r.get(6)?,
                    param_client: r.get(7)?,
                    history_created_at: r.get(8)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -------------------------------------------------------------------------
    // Info Trigger Popups (`u_info_trigger_basic`)
    // -------------------------------------------------------------------------

    pub fn add_info_trigger_basic(
        &self,
        user_id: i32,
        info_trigger_type: i32,
        limit_at: Option<i64>,
        description: Option<&str>,
        param_int: Option<i32>,
    ) -> Result<i64> {
        let conn = self.conn.lock();
        // Avoid queuing duplicate unread triggers for the exact same `(user_id, type, param_int)`.
        if let Some(pv) = param_int {
            let existing: Option<i64> = conn
                .query_row(
                    "SELECT trigger_id FROM u_info_trigger_basic \
                     WHERE user_id = ?1 AND info_trigger_type = ?2 AND param_int = ?3 \
                     LIMIT 1",
                    params![user_id, info_trigger_type, pv],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(tid) = existing {
                return Ok(tid);
            }
        }
        let trigger_id = next_unique_trigger_id();
        conn.execute(
            "INSERT INTO u_info_trigger_basic (trigger_id, user_id, info_trigger_type, limit_at, description, param_int) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![trigger_id, user_id, info_trigger_type, limit_at, description, param_int],
        )?;
        Ok(trigger_id)
    }

    pub fn list_info_triggers_basic(
        &self,
        user_id: i32,
        info_trigger_type: Option<i32>,
        param_int: Option<i32>,
    ) -> Result<Vec<UserInfoTriggerBasicRecord>> {
        let conn = self.conn.lock();
        let mut out = Vec::new();
        match (info_trigger_type, param_int) {
            (Some(tt), Some(pv)) => {
                let mut stmt = conn.prepare(
                    "SELECT trigger_id, user_id, info_trigger_type, limit_at, description, param_int \
                     FROM u_info_trigger_basic \
                     WHERE user_id = ?1 AND info_trigger_type = ?2 AND param_int = ?3 \
                     ORDER BY trigger_id ASC",
                )?;
                for row in stmt.query_map(params![user_id, tt, pv], |r| {
                    Ok(UserInfoTriggerBasicRecord {
                        trigger_id: r.get(0)?,
                        user_id: r.get(1)?,
                        info_trigger_type: r.get(2)?,
                        limit_at: r.get(3)?,
                        description: r.get(4)?,
                        param_int: r.get(5)?,
                    })
                })? {
                    out.push(row?);
                }
            }
            (Some(tt), None) => {
                let mut stmt = conn.prepare(
                    "SELECT trigger_id, user_id, info_trigger_type, limit_at, description, param_int \
                     FROM u_info_trigger_basic \
                     WHERE user_id = ?1 AND info_trigger_type = ?2 \
                     ORDER BY trigger_id ASC",
                )?;
                for row in stmt.query_map(params![user_id, tt], |r| {
                    Ok(UserInfoTriggerBasicRecord {
                        trigger_id: r.get(0)?,
                        user_id: r.get(1)?,
                        info_trigger_type: r.get(2)?,
                        limit_at: r.get(3)?,
                        description: r.get(4)?,
                        param_int: r.get(5)?,
                    })
                })? {
                    out.push(row?);
                }
            }
            _ => {
                let mut stmt = conn.prepare(
                    "SELECT trigger_id, user_id, info_trigger_type, limit_at, description, param_int \
                     FROM u_info_trigger_basic \
                     WHERE user_id = ?1 \
                     ORDER BY trigger_id ASC",
                )?;
                for row in stmt.query_map([user_id], |r| {
                    Ok(UserInfoTriggerBasicRecord {
                        trigger_id: r.get(0)?,
                        user_id: r.get(1)?,
                        info_trigger_type: r.get(2)?,
                        limit_at: r.get(3)?,
                        description: r.get(4)?,
                        param_int: r.get(5)?,
                    })
                })? {
                    out.push(row?);
                }
            }
        }
        Ok(out)
    }

    pub fn delete_info_trigger_basic(&self, user_id: i32, trigger_id: i64) -> Result<usize> {
        let conn = self.conn.lock();
        let n = conn.execute(
            "DELETE FROM u_info_trigger_basic WHERE user_id = ?1 AND trigger_id = ?2",
            params![user_id, trigger_id],
        )?;
        Ok(n)
    }

    pub fn delete_info_triggers_basic_by_type(
        &self,
        user_id: i32,
        info_trigger_type: i32,
    ) -> Result<usize> {
        let conn = self.conn.lock();
        let n = conn.execute(
            "DELETE FROM u_info_trigger_basic WHERE user_id = ?1 AND info_trigger_type = ?2",
            params![user_id, info_trigger_type],
        )?;
        Ok(n)
    }

    // -------------------------------------------------------------------------
    // Daily Live Play Counts (`u_live_daily_play`)
    // -------------------------------------------------------------------------

    pub fn get_live_daily_play(
        &self,
        user_id: i32,
        live_daily_id: i32,
        day_key: &str,
    ) -> Result<LiveDailyPlayRecord> {
        let conn = self.conn.lock();
        let rec = conn
            .query_row(
                "SELECT play_count, recovery_count FROM u_live_daily_play \
                 WHERE user_id = ?1 AND live_daily_id = ?2 AND day_key = ?3",
                params![user_id, live_daily_id, day_key],
                |r| {
                    Ok(LiveDailyPlayRecord {
                        live_daily_id,
                        day_key: day_key.to_string(),
                        play_count: r.get(0)?,
                        recovery_count: r.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(rec.unwrap_or(LiveDailyPlayRecord {
            live_daily_id,
            day_key: day_key.to_string(),
            play_count: 0,
            recovery_count: 0,
        }))
    }

    pub fn list_live_daily_plays_for_day(
        &self,
        user_id: i32,
        day_key: &str,
    ) -> Result<HashMap<i32, LiveDailyPlayRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT live_daily_id, play_count, recovery_count FROM u_live_daily_play \
             WHERE user_id = ?1 AND day_key = ?2",
        )?;
        let mut map = HashMap::new();
        for row in stmt.query_map(params![user_id, day_key], |r| {
            let live_daily_id: i32 = r.get(0)?;
            Ok(LiveDailyPlayRecord {
                live_daily_id,
                day_key: day_key.to_string(),
                play_count: r.get(1)?,
                recovery_count: r.get(2)?,
            })
        })? {
            let rec = row?;
            map.insert(rec.live_daily_id, rec);
        }
        Ok(map)
    }

    pub fn increment_live_daily_play(
        &self,
        user_id: i32,
        live_daily_id: i32,
        day_key: &str,
        plays: i32,
    ) -> Result<LiveDailyPlayRecord> {
        let delta = plays.max(1);
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO u_live_daily_play (user_id, live_daily_id, day_key, play_count, recovery_count) \
                 VALUES (?1, ?2, ?3, ?4, 0) \
                 ON CONFLICT(user_id, live_daily_id, day_key) DO UPDATE SET \
                     play_count = u_live_daily_play.play_count + excluded.play_count",
                params![user_id, live_daily_id, day_key, delta],
            )?;
        }
        self.get_live_daily_play(user_id, live_daily_id, day_key)
    }

    pub fn recover_live_daily_play(
        &self,
        user_id: i32,
        live_daily_id: i32,
        day_key: &str,
        max_recover: i32,
    ) -> Result<LiveDailyPlayRecord> {
        let cap = max_recover.max(0);
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO u_live_daily_play (user_id, live_daily_id, day_key, play_count, recovery_count) \
                 VALUES (?1, ?2, ?3, 0, CASE WHEN ?4 > 0 THEN 1 ELSE 0 END) \
                 ON CONFLICT(user_id, live_daily_id, day_key) DO UPDATE SET \
                     play_count = 0, \
                     recovery_count = MIN(?4, u_live_daily_play.recovery_count + 1)",
                params![user_id, live_daily_id, day_key, cap],
            )?;
        }
        self.get_live_daily_play(user_id, live_daily_id, day_key)
    }

    // -------------------------------------------------------------------------
    // Cross-Account Steady Voltage Ranking (`u_steady_voltage_ranking`)
    // -------------------------------------------------------------------------

    pub fn record_steady_voltage_score(
        &self,
        user_id: i32,
        ranking_id: i32,
        voltage: i32,
    ) -> Result<bool> {
        if voltage <= 0 {
            return Ok(false);
        }
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        let prev: Option<i32> = conn
            .query_row(
                "SELECT max_voltage FROM u_steady_voltage_ranking \
                 WHERE user_id = ?1 AND steady_voltage_ranking_master_id = ?2",
                params![user_id, ranking_id],
                |r| r.get(0),
            )
            .optional()?;
        let is_new_record = prev.is_none_or(|p| voltage > p);
        conn.execute(
            "INSERT INTO u_steady_voltage_ranking (user_id, steady_voltage_ranking_master_id, max_voltage, updated_at) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(user_id, steady_voltage_ranking_master_id) DO UPDATE SET \
                 max_voltage = MAX(u_steady_voltage_ranking.max_voltage, excluded.max_voltage), \
                 updated_at = CASE WHEN excluded.max_voltage > u_steady_voltage_ranking.max_voltage THEN excluded.updated_at ELSE u_steady_voltage_ranking.updated_at END",
            params![user_id, ranking_id, voltage, now],
        )?;
        Ok(is_new_record)
    }

    pub fn list_steady_voltage_rankings(
        &self,
        ranking_id: i32,
        limit: usize,
    ) -> Result<Vec<SteadyVoltageRankingRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, steady_voltage_ranking_master_id, max_voltage, updated_at \
             FROM u_steady_voltage_ranking \
             WHERE steady_voltage_ranking_master_id = ?1 AND max_voltage > 0 \
             ORDER BY max_voltage DESC, user_id ASC \
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![ranking_id, limit.max(1) as i64], |r| {
                Ok(SteadyVoltageRankingRecord {
                    user_id: r.get(0)?,
                    steady_voltage_ranking_master_id: r.get(1)?,
                    max_voltage: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_steady_voltage_user_rank(
        &self,
        ranking_id: i32,
        user_id: i32,
    ) -> Result<Option<(i32, i32)>> {
        let conn = self.conn.lock();
        let Some(score): Option<i32> = conn
            .query_row(
                "SELECT max_voltage FROM u_steady_voltage_ranking \
                 WHERE user_id = ?1 AND steady_voltage_ranking_master_id = ?2",
                params![user_id, ranking_id],
                |r| r.get(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let higher: i64 = conn.query_row(
            "SELECT COUNT(*) FROM u_steady_voltage_ranking \
             WHERE steady_voltage_ranking_master_id = ?1 AND max_voltage > ?2",
            params![ranking_id, score],
            |r| r.get(0),
        )?;
        Ok(Some(((higher + 1) as i32, score)))
    }
}
