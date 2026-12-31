use anyhow::{Context, Result, bail};
use chrono::Utc;
use idolfestive_core::RuntimeConfig;
use idolfestive_core::crypto::random_key_32;
use idolfestive_core::enums::*;
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::*;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserAuthData {
    pub user_id: i32,
    pub authorization_key: Vec<u8>,
    pub session_key: Vec<u8>,
    #[serde(default)]
    pub prev_session_key: Option<Vec<u8>>,
    pub authorization_count: i32,
    pub command_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSummary {
    pub user_id: i32,
    pub name: String,
    pub rank: i32,
    pub exp: i32,
    pub last_login_at: i64,
    pub tutorial_phase: i32,
    pub free_sns_coin: i32,
    pub game_money: i32,
    #[serde(default)]
    pub is_banned: bool,
    #[serde(default)]
    pub ban_expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserPresentItem {
    pub present_id: i64,
    pub content_type: i32,
    pub content_id: i32,
    pub content_amount: i32,
    pub title: String,
    pub created_at: i64,
    pub expired_at: i64,
}

/// Thread-safe transactional SQLite store for `userdata.db` (WAL mode, zero reflection).
pub struct UserDataStore {
    pub(crate) conn: Mutex<Connection>,
}

impl UserDataStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        let conn = Connection::open(db_path)
            .with_context(|| format!("failed to open userdata DB {}", db_path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;

             CREATE TABLE IF NOT EXISTS u_users (
                 user_id INTEGER PRIMARY KEY,
                 status_json TEXT NOT NULL,
                 model_json TEXT NOT NULL,
                 love_panels_json TEXT NOT NULL DEFAULT '[]',
                 login_json TEXT NOT NULL DEFAULT '{}',
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS u_authentication (
                 user_id INTEGER PRIMARY KEY,
                 authorization_key BLOB NOT NULL,
                 session_key BLOB NOT NULL,
                 authorization_count INTEGER NOT NULL DEFAULT 0,
                 command_id INTEGER NOT NULL DEFAULT 0
             );

             CREATE TABLE IF NOT EXISTS u_pass_word (
                 user_id INTEGER PRIMARY KEY,
                 hash TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS u_content (
                 user_id INTEGER NOT NULL,
                 content_type INTEGER NOT NULL,
                 content_id INTEGER NOT NULL,
                 content_amount INTEGER NOT NULL,
                 PRIMARY KEY (user_id, content_type, content_id)
             );

             CREATE TABLE IF NOT EXISTS u_present (
                 present_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 user_id INTEGER NOT NULL,
                 content_type INTEGER NOT NULL,
                 content_id INTEGER NOT NULL,
                 content_amount INTEGER NOT NULL,
                 title TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 expired_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS u_training_tree_cell (
                 user_id INTEGER NOT NULL,
                 card_master_id INTEGER NOT NULL,
                 cell_id INTEGER NOT NULL,
                 PRIMARY KEY (user_id, card_master_id, cell_id)
             );

             CREATE TABLE IF NOT EXISTS u_kv_state (
                 user_id INTEGER NOT NULL,
                 namespace TEXT NOT NULL,
                 state_key TEXT NOT NULL,
                 value_json TEXT NOT NULL,
                 PRIMARY KEY (user_id, namespace, state_key)
             );

             CREATE TABLE IF NOT EXISTS u_account_bans (
                 ban_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 user_id INTEGER NOT NULL,
                 ban_kind TEXT NOT NULL DEFAULT 'full',
                 caution_type INTEGER NOT NULL DEFAULT 20,
                 caution_scene INTEGER NOT NULL DEFAULT 12,
                 title TEXT NOT NULL,
                 reason TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 expires_at INTEGER NULL,
                 looked_at INTEGER NULL,
                 revoked_at INTEGER NULL,
                 revoked_by TEXT NULL,
                 revoke_reason TEXT NULL,
                 created_by TEXT NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_u_account_bans_active
                 ON u_account_bans (user_id, revoked_at, expires_at);

             CREATE TABLE IF NOT EXISTS u_identifier_bans (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 target_type TEXT NOT NULL,
                 target_value TEXT NOT NULL,
                 title TEXT NOT NULL,
                 reason TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 expires_at INTEGER NULL,
                 revoked_at INTEGER NULL,
                 revoked_by TEXT NULL,
                 created_by TEXT NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_u_identifier_bans_active
                 ON u_identifier_bans (target_type, target_value, revoked_at, expires_at);

             CREATE TABLE IF NOT EXISTS u_user_device_history (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 user_id INTEGER NOT NULL,
                 last_ip TEXT NOT NULL DEFAULT '',
                 resemara_id TEXT NOT NULL DEFAULT '',
                 device_token TEXT NOT NULL DEFAULT '',
                 device_name TEXT NOT NULL DEFAULT '',
                 first_seen_at INTEGER NOT NULL,
                 last_seen_at INTEGER NOT NULL,
                 UNIQUE(user_id, last_ip, resemara_id, device_token, device_name)
             );

             CREATE TABLE IF NOT EXISTS u_moderation_audit_log (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 ts INTEGER NOT NULL,
                 actor TEXT NOT NULL,
                 action TEXT NOT NULL,
                 target_type TEXT NOT NULL,
                 target_id TEXT NOT NULL,
                 details_json TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS u_crash_reports (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 received_at INTEGER NOT NULL,
                 source TEXT NOT NULL,
                 client_ip TEXT NOT NULL DEFAULT '',
                 app_id TEXT NOT NULL DEFAULT '',
                 content_type TEXT NOT NULL DEFAULT '',
                 payload_size INTEGER NOT NULL,
                 summary TEXT NOT NULL DEFAULT '',
                 body_preview TEXT NOT NULL DEFAULT '',
                 file_path TEXT NOT NULL DEFAULT ''
             );

             CREATE INDEX IF NOT EXISTS idx_u_crash_reports_received
                 ON u_crash_reports (received_at DESC);

             CREATE TABLE IF NOT EXISTS u_server_notice_ack (
                 user_id INTEGER NOT NULL,
                 notice_version INTEGER NOT NULL,
                 acknowledged_at INTEGER NOT NULL,
                 PRIMARY KEY (user_id, notice_version)
             );",
        )?;
        // Additive schema migration for pre-existing userdata.db files.
        let _ = conn.execute(
            "ALTER TABLE u_authentication ADD COLUMN prev_session_key BLOB",
            [],
        );
        // Auto-repair any presents previously delivered with legacy invalid login-bonus item IDs
        // so opening the in-game Present Box never stalls on a missing masterdata icon lookup.
        for (ct, old_id, new_id) in [
            (CONTENT_TYPE_GACHA_TICKET, 17005, 9002),
            (CONTENT_TYPE_GACHA_TICKET, 17006, 9015),
            (CONTENT_TYPE_CARD_EXP, 1300, 1100),
            (CONTENT_TYPE_RECOVERY_LP, 101, 1300),
            (CONTENT_TYPE_RECOVERY_LP, 102, 1301),
            (CONTENT_TYPE_SNS_COIN, 1001, 0),
            (CONTENT_TYPE_STORY_EVENT_UNLOCK, 21000, 17001),
        ] {
            let _ = conn.execute(
                "UPDATE u_present SET content_id = ?1 WHERE content_type = ?2 AND content_id = ?3",
                params![new_id, ct, old_id],
            );
        }
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.init_in_game_notices_schema_and_seed()?;
        store.init_rankings_and_events_schema()?;
        store.init_billing_receipts_schema()?;
        store.init_parity_schema()?;
        Ok(store)
    }

    pub fn user_exists(&self, user_id: i32) -> Result<bool> {
        let conn = self.conn.lock();
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM u_users WHERE user_id = ?1)",
            [user_id],
            |r| r.get(0),
        )?;
        Ok(exists)
    }

    pub fn user_count(&self) -> Result<i64> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM u_users", [], |r| r.get(0))?;
        Ok(count)
    }

    pub fn list_users(&self, limit: i64) -> Result<Vec<UserSummary>> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT u.user_id, u.status_json, \
                    EXISTS(SELECT 1 FROM u_account_bans b \
                           WHERE b.user_id = u.user_id AND b.ban_kind = 'full' \
                             AND b.revoked_at IS NULL AND (b.expires_at IS NULL OR b.expires_at > ?1)), \
                    (SELECT b.expires_at FROM u_account_bans b \
                     WHERE b.user_id = u.user_id AND b.ban_kind = 'full' \
                       AND b.revoked_at IS NULL AND (b.expires_at IS NULL OR b.expires_at > ?1) \
                     ORDER BY b.ban_id DESC LIMIT 1) \
             FROM u_users u ORDER BY u.updated_at DESC LIMIT ?2",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![now, limit], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })? {
            let (uid, raw, is_banned, ban_expires_at) = row?;
            if let Ok(st) = serde_json::from_str::<UserStatus>(&raw) {
                out.push(UserSummary {
                    user_id: uid,
                    name: st.name.dot_under_text,
                    rank: st.rank,
                    exp: st.exp,
                    last_login_at: st.last_login_at,
                    tutorial_phase: st.tutorial_phase,
                    free_sns_coin: st.free_sns_coin,
                    game_money: st.game_money,
                    is_banned,
                    ban_expires_at,
                });
            }
        }
        Ok(out)
    }

    pub fn create_new_account(
        &self,
        locale: &LocaleContext,
        cfg: &RuntimeConfig,
        requested_user_id: Option<i32>,
        password: &str,
    ) -> Result<(i32, UserAuthData)> {
        let now = Utc::now().timestamp();
        let tutorial_phase = if cfg.tutorial {
            TUTORIAL_PHASE_NAME_INPUT
        } else {
            TUTORIAL_PHASE_TUTORIAL_END
        };
        let tutorial_end_at = if cfg.tutorial { 0 } else { now };

        let status = UserStatus {
            name: LocalizedText::new("Newcomer"),
            nickname: LocalizedText::new("Newcomer"),
            last_login_at: now,
            rank: 1,
            exp: 0,
            message: LocalizedText::new("Hello!"),
            recommend_card_master_id: 100011001,
            max_friend_num: 99,
            live_point_full_at: now,
            live_point_broken: 10000,
            live_point_subscription_recovery_daily_count: 1,
            live_point_subscription_recovery_daily_reset_at: 1688137200,
            activity_point_count: 3,
            activity_point_reset_at: 1688137200,
            activity_point_payment_recovery_daily_count: 10,
            activity_point_payment_recovery_daily_reset_at: 1688137200,
            game_money: 1_000_000_000,
            card_exp: 1_000_000_000,
            free_sns_coin: 50_000,
            apple_sns_coin: 25_000,
            google_sns_coin: 25_000,
            subscription_coin: if cfg.subscription_mode
                == idolfestive_core::SubscriptionMode::InGameExchange
            {
                0
            } else {
                50_000
            },
            latest_live_deck_id: 1,
            main_lesson_deck_id: 1,
            favorite_member_id: 1,
            last_live_difficulty_id: 10001101,
            lp_magnification: 1,
            emblem_id: 10500521,
            tutorial_phase,
            tutorial_end_at,
            login_days: 0,
            navi_tap_recover_at: 1688137200,
            lesson_resume_status: 1,
            terms_of_use_version: 2,
            bootstrap_sifid_check_at: 1692471111782,
            gdpr_version: 4,
            member_guild_last_updated_at: 1659485328,
            ..Default::default()
        };

        let mut model = UserModel {
            user_status: status.clone(),
            ..Default::default()
        };

        // Populate initial members and starter R cards directly from real masterdata.db.
        let mut member_ids: Vec<i32> = locale.masterdata.members.keys().copied().collect();
        member_ids.sort_unstable();
        for mid in member_ids {
            let m = &locale.masterdata.members[&mid];
            model.user_member_by_member_id.insert(
                m.id,
                UserMember {
                    member_master_id: m.id,
                    custom_background_master_id: m.init.custom_background_m_id,
                    suit_master_id: m.init.suit_m_id,
                    love_point: m.init.love_point,
                    love_point_limit: m.init.love_point_limit,
                    love_level: m.init.love_level,
                    view_status: 1,
                    is_new: false,
                },
            );
            if m.init.suit_m_id > 0 {
                model.user_card_by_card_id.insert(
                    m.init.suit_m_id,
                    UserCard {
                        card_master_id: m.init.suit_m_id,
                        level: 1,
                        max_free_passive_skill: 1,
                        active_skill_level: 1,
                        passive_skill_a_level: 1,
                        passive_skill_b_level: 1,
                        passive_skill_c_level: 1,
                        acquired_at: now as i32,
                        ..Default::default()
                    },
                );
            }
        }

        for suit in locale.masterdata.suits.values() {
            if suit.suit_release_route == 2 {
                model.user_suit_by_suit_id.insert(
                    suit.id,
                    UserSuit {
                        suit_master_id: suit.id,
                        is_new: false,
                    },
                );
            }
        }

        let deck_prefix = locale.dictionary.resolve("k.m_sorter_deck_live");
        let lesson_prefix = locale.dictionary.resolve("k.m_sorter_deck_lesson");

        for base in [0i32, 10000i32] {
            for b in 1..=20 {
                let deck_id = base + b;
                let group_offset = 100 * ((deck_id - 1) % 3);
                let mut cids = [None; 9];
                for j in 0..9 {
                    let mid = (j as i32 + 1) + group_offset;
                    if let Some(m) = locale.masterdata.members.get(&mid) {
                        cids[j] = Some(m.init.suit_m_id);
                    }
                }
                model.user_live_deck_by_id.insert(
                    deck_id,
                    UserLiveDeck {
                        user_live_deck_id: deck_id,
                        name: LocalizedText::new(format!("{} {}", deck_prefix, deck_id)),
                        card_master_id_1: cids[0],
                        card_master_id_2: cids[1],
                        card_master_id_3: cids[2],
                        card_master_id_4: cids[3],
                        card_master_id_5: cids[4],
                        card_master_id_6: cids[5],
                        card_master_id_7: cids[6],
                        card_master_id_8: cids[7],
                        card_master_id_9: cids[8],
                        suit_master_id_1: cids[0],
                        suit_master_id_2: cids[1],
                        suit_master_id_3: cids[2],
                        suit_master_id_4: cids[3],
                        suit_master_id_5: cids[4],
                        suit_master_id_6: cids[5],
                        suit_master_id_7: cids[6],
                        suit_master_id_8: cids[7],
                        suit_master_id_9: cids[8],
                    },
                );

                for p in 1..=3 {
                    let c1 = cids[(p - 1) * 3];
                    let c2 = cids[(p - 1) * 3 + 1];
                    let c3 = cids[(p - 1) * 3 + 2];
                    let (icon_id, name_key) = locale.masterdata.get_live_party_info(
                        c1.unwrap_or(0),
                        c2.unwrap_or(0),
                        c3.unwrap_or(0),
                    );
                    let party_id = deck_id * 100 + p as i32;
                    model.user_live_party_by_id.insert(
                        party_id,
                        UserLiveParty {
                            party_id,
                            user_live_deck_id: deck_id,
                            name: LocalizedText::new(locale.dictionary.resolve(name_key)),
                            icon_master_id: icon_id,
                            card_master_id_1: c1,
                            card_master_id_2: c2,
                            card_master_id_3: c3,
                            user_accessory_id_1: None,
                            user_accessory_id_2: None,
                            user_accessory_id_3: None,
                        },
                    );
                }
            }
        }

        let mut lesson_cids = [None; 9];
        for j in 0..9 {
            let mid = j as i32 + 1;
            if let Some(m) = locale.masterdata.members.get(&mid) {
                lesson_cids[j] = Some(m.init.suit_m_id);
            }
        }
        for i in 1..=20 {
            let deck = if i == 1 {
                UserLessonDeck {
                    user_lesson_deck_id: i,
                    name: format!("{} {}", lesson_prefix, i),
                    card_master_id_1: lesson_cids[0],
                    card_master_id_2: lesson_cids[1],
                    card_master_id_3: lesson_cids[2],
                    card_master_id_4: lesson_cids[3],
                    card_master_id_5: lesson_cids[4],
                    card_master_id_6: lesson_cids[5],
                    card_master_id_7: lesson_cids[6],
                    card_master_id_8: lesson_cids[7],
                    card_master_id_9: lesson_cids[8],
                }
            } else {
                UserLessonDeck {
                    user_lesson_deck_id: i,
                    name: format!("{} {}", lesson_prefix, i),
                    ..Default::default()
                }
            };
            model.user_lesson_deck_by_id.insert(i, deck);
        }

        let auth = UserAuthData {
            user_id: requested_user_id.unwrap_or_else(|| {
                let raw = u32::from_le_bytes(random_key_32()[0..4].try_into().unwrap());
                ((raw % 900_000_000) + 100_000_000) as i32
            }),
            authorization_key: random_key_32(),
            session_key: random_key_32(),
            prev_session_key: None,
            authorization_count: 0,
            command_id: 0,
        };
        let uid = auth.user_id;

        let pw_hash = idolfestive_core::hash_password_argon2id(password)?;
        let status_json = serde_json::to_string(&status)?;
        let model_json = serde_json::to_string(&model)?;

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO u_users (user_id, status_json, model_json, love_panels_json, login_json, created_at, updated_at) \
             VALUES (?1, ?2, ?3, '[]', '{}', ?4, ?4)",
            params![uid, status_json, model_json, now],
        )?;
        tx.execute(
            "INSERT INTO u_authentication (user_id, authorization_key, session_key, authorization_count, command_id) \
             VALUES (?1, ?2, ?3, 0, 0)",
            params![uid, auth.authorization_key, auth.session_key],
        )?;
        tx.execute(
            "INSERT INTO u_pass_word (user_id, hash) VALUES (?1, ?2)",
            params![uid, pw_hash],
        )?;
        tx.commit()?;

        Ok((uid, auth))
    }

    pub fn get_auth(&self, user_id: i32) -> Result<Option<UserAuthData>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT user_id, authorization_key, session_key, prev_session_key, authorization_count, command_id \
                 FROM u_authentication WHERE user_id = ?1",
                [user_id],
                |r| {
                    Ok(UserAuthData {
                        user_id: r.get(0)?,
                        authorization_key: r.get(1)?,
                        session_key: r.get(2)?,
                        prev_session_key: r.get(3)?,
                        authorization_count: r.get(4)?,
                        command_id: r.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn save_auth(&self, auth: &UserAuthData) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO u_authentication \
             (user_id, authorization_key, session_key, prev_session_key, authorization_count, command_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                auth.user_id,
                auth.authorization_key,
                auth.session_key,
                auth.prev_session_key,
                auth.authorization_count,
                auth.command_id
            ],
        )?;
        Ok(())
    }

    /// Verifies a non-empty transfer password against the stored hash.
    /// Security best practice: fail closed when no password row exists or when the supplied
    /// password is empty so unprotected accounts cannot be hijacked via `/takeOver/*`.
    pub fn check_password(&self, user_id: i32, password: &str) -> Result<bool> {
        if password.trim().is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock();
        let hash: Option<String> = conn
            .query_row(
                "SELECT hash FROM u_pass_word WHERE user_id = ?1",
                [user_id],
                |r| r.get(0),
            )
            .optional()?;
        match hash {
            None => Ok(false),
            Some(h) if idolfestive_core::is_argon2id_hash(&h) => {
                Ok(idolfestive_core::verify_argon2id_password(password, &h))
            }
            Some(h) => Ok(bcrypt::verify(password, &h).unwrap_or(false)),
        }
    }

    pub fn set_password(&self, user_id: i32, password: &str) -> Result<()> {
        let hash = idolfestive_core::hash_password_argon2id(password)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO u_pass_word (user_id, hash) VALUES (?1, ?2)",
            params![user_id, hash],
        )?;
        Ok(())
    }

    /// Returns true if this account has a non-empty transfer password configured
    /// (accounts auto-created via in-game `/login/startup` start with an empty password).
    pub fn has_transfer_password(&self, user_id: i32) -> Result<bool> {
        let conn = self.conn.lock();
        let hash: Option<String> = conn
            .query_row(
                "SELECT hash FROM u_pass_word WHERE user_id = ?1",
                [user_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(h) = hash else {
            return Ok(false);
        };
        if idolfestive_core::is_argon2id_hash(&h) {
            Ok(!idolfestive_core::verify_argon2id_password("", &h))
        } else {
            Ok(!bcrypt::verify("", &h).unwrap_or(false))
        }
    }

    pub fn load_user_model(&self, user_id: i32) -> Result<Option<(UserModel, Vec<MemberLovePanel>)>> {
        let conn = self.conn.lock();
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT model_json, love_panels_json FROM u_users WHERE user_id = ?1",
                [user_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((model_json, panels_json)) = row else {
            return Ok(None);
        };
        let model: UserModel = serde_json::from_str(&model_json)?;
        let panels: Vec<MemberLovePanel> = serde_json::from_str(&panels_json)?;
        Ok(Some((model, panels)))
    }

    pub fn save_user_model(
        &self,
        user_id: i32,
        model: &UserModel,
        panels: &[MemberLovePanel],
    ) -> Result<()> {
        let now = Utc::now().timestamp();
        let status_json = serde_json::to_string(&model.user_status)?;
        let model_json = serde_json::to_string(model)?;
        let panels_json = serde_json::to_string(panels)?;
        let conn = self.conn.lock();
        let updated = conn.execute(
            "UPDATE u_users SET status_json = ?2, model_json = ?3, love_panels_json = ?4, updated_at = ?5 \
             WHERE user_id = ?1",
            params![user_id, status_json, model_json, panels_json, now],
        )?;
        if updated == 0 {
            bail!("user {} does not exist in u_users", user_id);
        }
        Ok(())
    }

    pub fn add_content(&self, user_id: i32, content: Content) -> Result<i32> {
        let conn = self.conn.lock();
        let current: i32 = conn
            .query_row(
                "SELECT content_amount FROM u_content WHERE user_id = ?1 AND content_type = ?2 AND content_id = ?3",
                params![user_id, content.content_type, content.content_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let next = current.saturating_add(content.content_amount).max(0);
        conn.execute(
            "INSERT OR REPLACE INTO u_content (user_id, content_type, content_id, content_amount) \
             VALUES (?1, ?2, ?3, ?4)",
            params![user_id, content.content_type, content.content_id, next],
        )?;
        Ok(next)
    }

    pub fn list_contents(&self, user_id: i32) -> Result<HashMap<(i32, i32), i32>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT content_type, content_id, content_amount FROM u_content WHERE user_id = ?1",
        )?;
        let mut out = HashMap::new();
        for r in stmt.query_map([user_id], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                row.get::<_, i32>(1)?,
                row.get::<_, i32>(2)?,
            ))
        })? {
            let (ct, cid, amt) = r?;
            out.insert((ct, cid), amt);
        }
        Ok(out)
    }

    pub fn add_present(
        &self,
        user_id: i32,
        content: Content,
        title: &str,
        expire_days: i64,
    ) -> Result<i64> {
        let now = Utc::now().timestamp();
        let exp = now + expire_days * 86_400;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_present (user_id, content_type, content_id, content_amount, title, created_at, expired_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                user_id,
                content.content_type,
                content.content_id,
                content.content_amount,
                title,
                now,
                exp
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn add_presents_bulk(
        &self,
        user_id: i32,
        items: &[Content],
        title: &str,
        expire_days: i64,
    ) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let now = Utc::now().timestamp();
        let exp = now + expire_days * 86_400;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO u_present (user_id, content_type, content_id, content_amount, title, created_at, expired_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for content in items {
                stmt.execute(params![
                    user_id,
                    content.content_type,
                    content.content_id,
                    content.content_amount,
                    title,
                    now,
                    exp
                ])?;
            }
        }
        tx.commit()?;
        Ok(items.len())
    }

    pub fn list_presents(&self, user_id: i32) -> Result<Vec<UserPresentItem>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT present_id, content_type, content_id, content_amount, title, created_at, expired_at \
             FROM u_present WHERE user_id = ?1 ORDER BY present_id DESC",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map([user_id], |row| {
            Ok(UserPresentItem {
                present_id: row.get(0)?,
                content_type: row.get(1)?,
                content_id: row.get(2)?,
                content_amount: row.get(3)?,
                title: row.get(4)?,
                created_at: row.get(5)?,
                expired_at: row.get(6)?,
            })
        })? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn remove_presents(&self, user_id: i32, ids: &[i64]) -> Result<Vec<UserPresentItem>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut claimed = Vec::new();
        for &pid in ids {
            let item: Option<UserPresentItem> = tx
                .query_row(
                    "SELECT present_id, content_type, content_id, content_amount, title, created_at, expired_at \
                     FROM u_present WHERE user_id = ?1 AND present_id = ?2",
                    params![user_id, pid],
                    |row| {
                        Ok(UserPresentItem {
                            present_id: row.get(0)?,
                            content_type: row.get(1)?,
                            content_id: row.get(2)?,
                            content_amount: row.get(3)?,
                            title: row.get(4)?,
                            created_at: row.get(5)?,
                            expired_at: row.get(6)?,
                        })
                    },
                )
                .optional()?;
            if let Some(p) = item {
                tx.execute(
                    "DELETE FROM u_present WHERE user_id = ?1 AND present_id = ?2",
                    params![user_id, pid],
                )?;
                claimed.push(p);
            }
        }
        tx.commit()?;
        Ok(claimed)
    }

    pub fn set_kv(&self, user_id: i32, namespace: &str, key: &str, value: &Value) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO u_kv_state (user_id, namespace, state_key, value_json) \
             VALUES (?1, ?2, ?3, ?4)",
            params![user_id, namespace, key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn get_kv(&self, user_id: i32, namespace: &str, key: &str) -> Result<Option<Value>> {
        let conn = self.conn.lock();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM u_kv_state WHERE user_id = ?1 AND namespace = ?2 AND state_key = ?3",
                params![user_id, namespace, key],
                |r| r.get(0),
            )
            .optional()?;
        raw.map(|s| serde_json::from_str(&s).map_err(anyhow::Error::from))
            .transpose()
    }

    pub fn delete_kv(&self, user_id: i32, namespace: &str, key: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM u_kv_state WHERE user_id = ?1 AND namespace = ?2 AND state_key = ?3",
            params![user_id, namespace, key],
        )?;
        Ok(())
    }

    pub fn add_training_tree_cells(
        &self,
        user_id: i32,
        card_master_id: i32,
        cell_ids: &[i32],
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        for &cid in cell_ids {
            tx.execute(
                "INSERT OR IGNORE INTO u_training_tree_cell (user_id, card_master_id, cell_id) \
                 VALUES (?1, ?2, ?3)",
                params![user_id, card_master_id, cid],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_training_tree_cells(
        &self,
        user_id: i32,
        card_master_id: i32,
    ) -> Result<Vec<i32>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT cell_id FROM u_training_tree_cell \
             WHERE user_id = ?1 AND card_master_id = ?2 ORDER BY cell_id ASC",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![user_id, card_master_id], |r| r.get::<_, i32>(0))? {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn export_account_json(&self, user_id: i32) -> Result<Option<Value>> {
        let Some((model, panels)) = self.load_user_model(user_id)? else {
            return Ok(None);
        };
        let contents = self.list_contents(user_id)?;
        let presents = self.list_presents(user_id)?;
        Ok(Some(serde_json::json!({
            "user_id": user_id,
            "user_model": model,
            "member_love_panels": panels,
            "contents": contents.into_iter().map(|((ct, cid), amt)| Content {
                content_type: ct,
                content_id: cid,
                content_amount: amt,
            }).collect::<Vec<_>>(),
            "presents": presents,
        })))
    }

    pub fn delete_account(&self, user_id: i32) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let removed = tx.execute("DELETE FROM u_users WHERE user_id = ?1", [user_id])?;
        tx.execute("DELETE FROM u_authentication WHERE user_id = ?1", [user_id])?;
        tx.execute("DELETE FROM u_pass_word WHERE user_id = ?1", [user_id])?;
        tx.execute("DELETE FROM u_content WHERE user_id = ?1", [user_id])?;
        tx.execute("DELETE FROM u_present WHERE user_id = ?1", [user_id])?;
        tx.execute(
            "DELETE FROM u_training_tree_cell WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute("DELETE FROM u_kv_state WHERE user_id = ?1", [user_id])?;
        tx.execute(
            "DELETE FROM u_user_device_history WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_friend_status WHERE user_id = ?1 OR other_user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_live_partner_card WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_tower_card_used_count WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_tower_voltage_ranking_score WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_beginner_challenge_cell WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_member_guild_progress WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_login_bonus WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_present_history_item WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_info_trigger_basic WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_live_daily_play WHERE user_id = ?1",
            [user_id],
        )?;
        tx.execute(
            "DELETE FROM u_steady_voltage_ranking WHERE user_id = ?1",
            [user_id],
        )?;
        tx.commit()?;
        Ok(removed > 0)
    }
}

/// Generates a 12-character typo-resistant alphanumeric transfer password code accepted
/// cleanly by the SIFAS in-game Data Link / Transfer ID input box.
pub fn generate_transfer_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let entropy = random_key_32();
    entropy
        .iter()
        .take(12)
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect()
}

/// Validates a user-entered or generated transfer password code for manual account creation
/// or multi-device transfer setup.
pub fn validate_transfer_password(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!(
            "A transfer password code is required before proceeding so you can access this account in-game (Title Screen -> Data Link -> Transfer ID)."
        );
    }
    if trimmed.len() < 4 || trimmed.len() > 32 {
        anyhow::bail!("Transfer password code must be between 4 and 32 characters.");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_graphic() && !b.is_ascii_whitespace())
    {
        anyhow::bail!(
            "Transfer password code must use standard ASCII letters, digits, or symbols without spaces."
        );
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn transfer_code_generation_validation_and_persistence_work() {
        let code = generate_transfer_code();
        assert_eq!(code.len(), 12);
        assert_eq!(validate_transfer_password(&code).unwrap(), code);
        assert!(validate_transfer_password("").is_err());
        assert!(validate_transfer_password("abc").is_err());
        assert!(validate_transfer_password("has space").is_err());

        let tmp_db = PathBuf::from(std::env::temp_dir()).join(format!(
            "idolfestive_transfer_code_test_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp_db);
        let store = UserDataStore::open(&tmp_db).unwrap();

        let uid = 234567890;
        assert!(!store.has_transfer_password(uid).unwrap());
        assert!(!store.check_password(uid, "").unwrap());

        store.set_password(uid, "").unwrap();
        assert!(!store.has_transfer_password(uid).unwrap());
        assert!(!store.check_password(uid, "").unwrap());

        store.set_password(uid, &code).unwrap();
        assert!(store.has_transfer_password(uid).unwrap());
        assert!(store.check_password(uid, &code).unwrap());
        assert!(!store.check_password(uid, "").unwrap());
        assert!(!store.check_password(uid, "WRONG1234").unwrap());

        let _ = std::fs::remove_file(&tmp_db);
    }

    #[test]
    fn delete_account_removes_user_and_related_rows_atomically() {
        let tmp_db = PathBuf::from(std::env::temp_dir()).join(format!(
            "idolfestive_delete_user_test_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp_db);
        let store = UserDataStore::open(&tmp_db).unwrap();

        let uid = 123456789;
        let now = Utc::now().timestamp();
        let status = UserStatus::default();
        let model = UserModel::default();
        {
            let conn = store.conn.lock();
            conn.execute(
                "INSERT INTO u_users (user_id, status_json, model_json, love_panels_json, login_json, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, '[]', '{}', ?4, ?4)",
                params![
                    uid,
                    serde_json::to_string(&status).unwrap(),
                    serde_json::to_string(&model).unwrap(),
                    now
                ],
            )
            .unwrap();
        }
        store
            .add_present(
                uid,
                Content {
                    content_type: 1,
                    content_id: 0,
                    content_amount: 500,
                },
                "Test Gift",
                30,
            )
            .unwrap();
        assert!(store.user_exists(uid).unwrap());
        assert_eq!(store.list_presents(uid).unwrap().len(), 1);

        assert!(store.delete_account(uid).unwrap());
        assert!(!store.user_exists(uid).unwrap());
        assert!(store.list_presents(uid).unwrap().is_empty());
        assert!(!store.delete_account(uid).unwrap());

        let _ = std::fs::remove_file(&tmp_db);
    }
}
