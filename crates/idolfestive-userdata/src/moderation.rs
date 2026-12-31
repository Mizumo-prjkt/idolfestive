use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use idolfestive_core::crypto::random_key_32;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::net::IpAddr;

use crate::store::UserDataStore;

pub const CAUTION_TYPE_WARNING: i32 = 10;
pub const CAUTION_TYPE_RESTRICTION: i32 = 20;
pub const CAUTION_SCENE_HOME: i32 = 12;

pub const BAN_KIND_FULL: &str = "full";
pub const BAN_KIND_WARNING: &str = "warning";
pub const BAN_KIND_SCENE: &str = "scene_restriction";

pub const IDENTIFIER_TYPE_IP: &str = "ip";
pub const IDENTIFIER_TYPE_RESEMARA_ID: &str = "resemara_id";
pub const IDENTIFIER_TYPE_DEVICE_TOKEN: &str = "device_token";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountBanRecord {
    pub ban_id: i64,
    pub user_id: i32,
    pub ban_kind: String,
    pub caution_type: i32,
    pub caution_scene: i32,
    pub title: String,
    pub reason: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub looked_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub revoked_by: Option<String>,
    pub revoke_reason: Option<String>,
    pub created_by: String,
}

impl AccountBanRecord {
    pub fn is_active(&self, now: i64) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|exp| exp > now)
    }

    pub fn format_expiry_utc(&self) -> String {
        format_expiry_label(self.expires_at)
    }

    pub fn format_caution_message(&self) -> String {
        let base = if self.reason.trim().is_empty() {
            "Your account has been restricted by a server administrator.".to_string()
        } else {
            self.reason.trim().to_string()
        };
        match self.expires_at {
            Some(ts) => format!("{}\n\nExpires: {}", base, format_unix_utc(ts)),
            None => format!("{}\n\nDuration: Permanent", base),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentifierBanRecord {
    pub id: i64,
    pub target_type: String,
    pub target_value: String,
    pub title: String,
    pub reason: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub revoked_by: Option<String>,
    pub created_by: String,
}

impl IdentifierBanRecord {
    pub fn is_active(&self, now: i64) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|exp| exp > now)
    }

    pub fn format_expiry_utc(&self) -> String {
        format_expiry_label(self.expires_at)
    }

    pub fn format_caution_message(&self) -> String {
        let base = if self.reason.trim().is_empty() {
            "Access from this device or network has been restricted by a server administrator."
                .to_string()
        } else {
            self.reason.trim().to_string()
        };
        match self.expires_at {
            Some(ts) => format!("{}\n\nExpires: {}", base, format_unix_utc(ts)),
            None => format!("{}\n\nDuration: Permanent", base),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserDeviceRecord {
    pub user_id: i32,
    pub last_ip: String,
    pub resemara_id: String,
    pub device_token: String,
    pub device_name: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModerationAuditEntry {
    pub id: i64,
    pub ts: i64,
    pub actor: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub details_json: String,
}

pub fn format_unix_utc(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

pub fn format_expiry_label(expires_at: Option<i64>) -> String {
    match expires_at {
        Some(ts) => format_unix_utc(ts),
        None => "Permanent".to_string(),
    }
}

/// Parses human-friendly ban duration strings (`permanent`, `30m`, `1h`, `24h`, `7d`, `30d`, or seconds).
pub fn parse_duration_spec(spec: &str) -> Result<Option<i64>> {
    let s = spec.trim().to_ascii_lowercase();
    if s.is_empty() || s == "permanent" || s == "perm" || s == "forever" || s == "0" {
        return Ok(None);
    }
    let (num_str, mult): (&str, i64) = if let Some(n) = s.strip_suffix('d') {
        (n, 86_400)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3_600)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60)
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1)
    } else {
        (s.as_str(), 1)
    };
    let val: i64 = num_str
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid duration '{}'; use permanent, 30m, 1h, 24h, 7d, 30d, or seconds", spec))?;
    if val <= 0 {
        bail!("ban duration must be greater than zero (or 'permanent')");
    }
    Ok(Some(val.saturating_mul(mult)))
}

pub fn is_loopback_target(ip: &str) -> bool {
    let trimmed = ip.trim();
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed
        .parse::<IpAddr>()
        .map(|addr| addr.is_loopback())
        .unwrap_or(false)
}

fn map_account_ban_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccountBanRecord> {
    Ok(AccountBanRecord {
        ban_id: r.get(0)?,
        user_id: r.get(1)?,
        ban_kind: r.get(2)?,
        caution_type: r.get(3)?,
        caution_scene: r.get(4)?,
        title: r.get(5)?,
        reason: r.get(6)?,
        created_at: r.get(7)?,
        expires_at: r.get(8)?,
        looked_at: r.get(9)?,
        revoked_at: r.get(10)?,
        revoked_by: r.get(11)?,
        revoke_reason: r.get(12)?,
        created_by: r.get(13)?,
    })
}

fn map_identifier_ban_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<IdentifierBanRecord> {
    Ok(IdentifierBanRecord {
        id: r.get(0)?,
        target_type: r.get(1)?,
        target_value: r.get(2)?,
        title: r.get(3)?,
        reason: r.get(4)?,
        created_at: r.get(5)?,
        expires_at: r.get(6)?,
        revoked_at: r.get(7)?,
        revoked_by: r.get(8)?,
        created_by: r.get(9)?,
    })
}

impl UserDataStore {
    #[allow(clippy::too_many_arguments)]
    pub fn ban_account(
        &self,
        user_id: i32,
        ban_kind: &str,
        caution_type: i32,
        caution_scene: i32,
        title: &str,
        reason: &str,
        duration_secs: Option<i64>,
        actor: &str,
    ) -> Result<AccountBanRecord> {
        if !self.user_exists(user_id)? {
            bail!("account #{} does not exist", user_id);
        }
        let clean_kind = match ban_kind.trim() {
            BAN_KIND_WARNING => BAN_KIND_WARNING,
            BAN_KIND_SCENE => BAN_KIND_SCENE,
            _ => BAN_KIND_FULL,
        };
        let clean_title = if title.trim().is_empty() {
            if clean_kind == BAN_KIND_WARNING {
                "Administrator Notice"
            } else {
                "Account Suspended"
            }
        } else {
            title.trim()
        };
        let clean_reason = if reason.trim().is_empty() {
            "Violation of server rules."
        } else {
            reason.trim()
        };
        let clean_actor = if actor.trim().is_empty() {
            "admin"
        } else {
            actor.trim()
        };

        let now = Utc::now().timestamp();
        let expires_at = duration_secs.map(|d| now.saturating_add(d.max(1)));
        let eff_caution_type = if clean_kind == BAN_KIND_WARNING {
            CAUTION_TYPE_WARNING
        } else if caution_type > 0 {
            caution_type
        } else {
            CAUTION_TYPE_RESTRICTION
        };
        let eff_caution_scene = if caution_scene > 0 {
            caution_scene
        } else {
            CAUTION_SCENE_HOME
        };

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO u_account_bans \
             (user_id, ban_kind, caution_type, caution_scene, title, reason, created_at, expires_at, created_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                user_id,
                clean_kind,
                eff_caution_type,
                eff_caution_scene,
                clean_title,
                clean_reason,
                now,
                expires_at,
                clean_actor
            ],
        )?;
        let ban_id = tx.last_insert_rowid();

        // Full bans rotate session_key immediately while preserving prev_session_key so an active
        // client authenticates once more and receives the native HTTP 403 Caution ban popup.
        if clean_kind == BAN_KIND_FULL {
            let next_key = random_key_32();
            tx.execute(
                "UPDATE u_authentication \
                 SET prev_session_key = session_key, session_key = ?1 \
                 WHERE user_id = ?2",
                params![next_key, user_id],
            )?;
        }

        let audit_details = json!({
            "ban_id": ban_id,
            "ban_kind": clean_kind,
            "caution_type": eff_caution_type,
            "caution_scene": eff_caution_scene,
            "title": clean_title,
            "reason": clean_reason,
            "expires_at": expires_at
        });
        tx.execute(
            "INSERT INTO u_moderation_audit_log (ts, actor, action, target_type, target_id, details_json) \
             VALUES (?1, ?2, ?3, 'account', ?4, ?5)",
            params![
                now,
                clean_actor,
                if clean_kind == BAN_KIND_WARNING { "warn" } else { "ban" },
                user_id.to_string(),
                audit_details.to_string()
            ],
        )?;
        tx.commit()?;

        Ok(AccountBanRecord {
            ban_id,
            user_id,
            ban_kind: clean_kind.to_string(),
            caution_type: eff_caution_type,
            caution_scene: eff_caution_scene,
            title: clean_title.to_string(),
            reason: clean_reason.to_string(),
            created_at: now,
            expires_at,
            looked_at: None,
            revoked_at: None,
            revoked_by: None,
            revoke_reason: None,
            created_by: clean_actor.to_string(),
        })
    }

    pub fn unban_account(
        &self,
        user_id: i32,
        actor: &str,
        revoke_reason: &str,
    ) -> Result<usize> {
        let now = Utc::now().timestamp();
        let clean_actor = if actor.trim().is_empty() {
            "admin"
        } else {
            actor.trim()
        };
        let clean_reason = revoke_reason.trim();

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let updated = tx.execute(
            "UPDATE u_account_bans \
             SET revoked_at = ?1, revoked_by = ?2, revoke_reason = ?3 \
             WHERE user_id = ?4 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1)",
            params![now, clean_actor, clean_reason, user_id],
        )?;
        tx.execute(
            "UPDATE u_authentication SET prev_session_key = NULL WHERE user_id = ?1",
            [user_id],
        )?;
        if updated > 0 {
            let details = json!({
                "revoked_count": updated,
                "revoke_reason": clean_reason
            });
            tx.execute(
                "INSERT INTO u_moderation_audit_log (ts, actor, action, target_type, target_id, details_json) \
                 VALUES (?1, ?2, 'unban', 'account', ?3, ?4)",
                params![now, clean_actor, user_id.to_string(), details.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(updated)
    }

    /// Rotates an account's `session_key` without banning it, forcing an immediate reboot on its next RPC.
    pub fn kick_account_session(
        &self,
        user_id: i32,
        actor: &str,
        reason: &str,
    ) -> Result<bool> {
        let now = Utc::now().timestamp();
        let clean_actor = if actor.trim().is_empty() {
            "admin"
        } else {
            actor.trim()
        };
        let next_key = random_key_32();

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE u_authentication SET session_key = ?1, prev_session_key = NULL WHERE user_id = ?2",
            params![next_key, user_id],
        )?;
        if changed > 0 {
            let details = json!({ "reason": reason.trim() });
            tx.execute(
                "INSERT INTO u_moderation_audit_log (ts, actor, action, target_type, target_id, details_json) \
                 VALUES (?1, ?2, 'kick_session', 'account', ?3, ?4)",
                params![now, clean_actor, user_id.to_string(), details.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn active_full_ban_for_user(&self, user_id: i32) -> Result<Option<AccountBanRecord>> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT ban_id, user_id, ban_kind, caution_type, caution_scene, title, reason, \
                        created_at, expires_at, looked_at, revoked_at, revoked_by, revoke_reason, created_by \
                 FROM u_account_bans \
                 WHERE user_id = ?1 AND ban_kind = 'full' AND revoked_at IS NULL \
                   AND (expires_at IS NULL OR expires_at > ?2) \
                 ORDER BY ban_id DESC LIMIT 1",
                params![user_id, now],
                map_account_ban_row,
            )
            .optional()?;
        Ok(row)
    }

    pub fn active_soft_cautions_for_user(&self, user_id: i32) -> Result<Vec<AccountBanRecord>> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT ban_id, user_id, ban_kind, caution_type, caution_scene, title, reason, \
                    created_at, expires_at, looked_at, revoked_at, revoked_by, revoke_reason, created_by \
             FROM u_account_bans \
             WHERE user_id = ?1 AND ban_kind != 'full' AND revoked_at IS NULL \
               AND (expires_at IS NULL OR expires_at > ?2) \
               AND (ban_kind = 'scene_restriction' OR looked_at IS NULL) \
             ORDER BY ban_id ASC",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![user_id, now], map_account_ban_row)? {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn mark_caution_read(&self, user_id: i32, ban_id: i64) -> Result<()> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE u_account_bans SET looked_at = ?1 WHERE user_id = ?2 AND ban_id = ?3",
            params![now, user_id, ban_id],
        )?;
        Ok(())
    }

    pub fn list_account_bans(
        &self,
        user_id: Option<i32>,
        active_only: bool,
        limit: i64,
    ) -> Result<Vec<AccountBanRecord>> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        let mut out = Vec::new();
        match (user_id, active_only) {
            (Some(uid), true) => {
                let mut stmt = conn.prepare(
                    "SELECT ban_id, user_id, ban_kind, caution_type, caution_scene, title, reason, \
                            created_at, expires_at, looked_at, revoked_at, revoked_by, revoke_reason, created_by \
                     FROM u_account_bans \
                     WHERE user_id = ?1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?2) \
                     ORDER BY ban_id DESC LIMIT ?3",
                )?;
                for row in stmt.query_map(params![uid, now, limit], map_account_ban_row)? {
                    out.push(row?);
                }
            }
            (Some(uid), false) => {
                let mut stmt = conn.prepare(
                    "SELECT ban_id, user_id, ban_kind, caution_type, caution_scene, title, reason, \
                            created_at, expires_at, looked_at, revoked_at, revoked_by, revoke_reason, created_by \
                     FROM u_account_bans \
                     WHERE user_id = ?1 ORDER BY ban_id DESC LIMIT ?2",
                )?;
                for row in stmt.query_map(params![uid, limit], map_account_ban_row)? {
                    out.push(row?);
                }
            }
            (None, true) => {
                let mut stmt = conn.prepare(
                    "SELECT ban_id, user_id, ban_kind, caution_type, caution_scene, title, reason, \
                            created_at, expires_at, looked_at, revoked_at, revoked_by, revoke_reason, created_by \
                     FROM u_account_bans \
                     WHERE revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1) \
                     ORDER BY ban_id DESC LIMIT ?2",
                )?;
                for row in stmt.query_map(params![now, limit], map_account_ban_row)? {
                    out.push(row?);
                }
            }
            (None, false) => {
                let mut stmt = conn.prepare(
                    "SELECT ban_id, user_id, ban_kind, caution_type, caution_scene, title, reason, \
                            created_at, expires_at, looked_at, revoked_at, revoked_by, revoke_reason, created_by \
                     FROM u_account_bans \
                     ORDER BY ban_id DESC LIMIT ?1",
                )?;
                for row in stmt.query_map([limit], map_account_ban_row)? {
                    out.push(row?);
                }
            }
        }
        Ok(out)
    }

    pub fn active_ban_count(&self) -> Result<i64> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        let acct: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT user_id) FROM u_account_bans \
             WHERE ban_kind = 'full' AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1)",
            [now],
            |r| r.get(0),
        )?;
        let ident: i64 = conn.query_row(
            "SELECT COUNT(*) FROM u_identifier_bans \
             WHERE revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1)",
            [now],
            |r| r.get(0),
        )?;
        Ok(acct + ident)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ban_identifier(
        &self,
        target_type: &str,
        target_value: &str,
        title: &str,
        reason: &str,
        duration_secs: Option<i64>,
        actor: &str,
        allow_loopback: bool,
    ) -> Result<IdentifierBanRecord> {
        let clean_type = match target_type.trim() {
            IDENTIFIER_TYPE_IP => IDENTIFIER_TYPE_IP,
            IDENTIFIER_TYPE_RESEMARA_ID => IDENTIFIER_TYPE_RESEMARA_ID,
            IDENTIFIER_TYPE_DEVICE_TOKEN => IDENTIFIER_TYPE_DEVICE_TOKEN,
            other => bail!("unsupported identifier ban type '{}'", other),
        };
        let clean_val = target_value.trim();
        if clean_val.is_empty() {
            bail!("identifier value cannot be empty");
        }
        if clean_type == IDENTIFIER_TYPE_IP && !allow_loopback && is_loopback_target(clean_val) {
            bail!(
                "refusing to ban loopback address '{}' (breaks local ADB reverse play); pass explicit override if intended",
                clean_val
            );
        }

        let clean_title = if title.trim().is_empty() {
            "Access Restricted"
        } else {
            title.trim()
        };
        let clean_reason = if reason.trim().is_empty() {
            "Access from this device or network has been restricted."
        } else {
            reason.trim()
        };
        let clean_actor = if actor.trim().is_empty() {
            "admin"
        } else {
            actor.trim()
        };
        let now = Utc::now().timestamp();
        let expires_at = duration_secs.map(|d| now.saturating_add(d.max(1)));

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO u_identifier_bans \
             (target_type, target_value, title, reason, created_at, expires_at, created_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                clean_type,
                clean_val,
                clean_title,
                clean_reason,
                now,
                expires_at,
                clean_actor
            ],
        )?;
        let id = tx.last_insert_rowid();
        let details = json!({
            "ban_id": id,
            "title": clean_title,
            "reason": clean_reason,
            "expires_at": expires_at
        });
        tx.execute(
            "INSERT INTO u_moderation_audit_log (ts, actor, action, target_type, target_id, details_json) \
             VALUES (?1, ?2, 'ban_identifier', ?3, ?4, ?5)",
            params![now, clean_actor, clean_type, clean_val, details.to_string()],
        )?;
        tx.commit()?;

        Ok(IdentifierBanRecord {
            id,
            target_type: clean_type.to_string(),
            target_value: clean_val.to_string(),
            title: clean_title.to_string(),
            reason: clean_reason.to_string(),
            created_at: now,
            expires_at,
            revoked_at: None,
            revoked_by: None,
            created_by: clean_actor.to_string(),
        })
    }

    pub fn unban_identifier(&self, id: i64, actor: &str) -> Result<bool> {
        let now = Utc::now().timestamp();
        let clean_actor = if actor.trim().is_empty() {
            "admin"
        } else {
            actor.trim()
        };
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let updated = tx.execute(
            "UPDATE u_identifier_bans SET revoked_at = ?1, revoked_by = ?2 \
             WHERE id = ?3 AND revoked_at IS NULL",
            params![now, clean_actor, id],
        )?;
        if updated > 0 {
            tx.execute(
                "INSERT INTO u_moderation_audit_log (ts, actor, action, target_type, target_id, details_json) \
                 VALUES (?1, ?2, 'unban_identifier', 'identifier_ban', ?3, '{}')",
                params![now, clean_actor, id.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(updated > 0)
    }

    pub fn active_identifier_ban(
        &self,
        ip: Option<&str>,
        resemara_id: Option<&str>,
        device_token: Option<&str>,
    ) -> Result<Option<IdentifierBanRecord>> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        let candidates = [
            (IDENTIFIER_TYPE_IP, ip),
            (IDENTIFIER_TYPE_RESEMARA_ID, resemara_id),
            (IDENTIFIER_TYPE_DEVICE_TOKEN, device_token),
        ];
        for (kind, maybe_val) in candidates {
            let Some(val) = maybe_val.map(str::trim).filter(|v| !v.is_empty()) else {
                continue;
            };
            let found = conn
                .query_row(
                    "SELECT id, target_type, target_value, title, reason, created_at, expires_at, \
                            revoked_at, revoked_by, created_by \
                     FROM u_identifier_bans \
                     WHERE target_type = ?1 AND target_value = ?2 AND revoked_at IS NULL \
                       AND (expires_at IS NULL OR expires_at > ?3) \
                     ORDER BY id DESC LIMIT 1",
                    params![kind, val, now],
                    map_identifier_ban_row,
                )
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    pub fn list_identifier_bans(
        &self,
        active_only: bool,
        limit: i64,
    ) -> Result<Vec<IdentifierBanRecord>> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        let mut out = Vec::new();
        if active_only {
            let mut stmt = conn.prepare(
                "SELECT id, target_type, target_value, title, reason, created_at, expires_at, \
                        revoked_at, revoked_by, created_by \
                 FROM u_identifier_bans \
                 WHERE revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1) \
                 ORDER BY id DESC LIMIT ?2",
            )?;
            for row in stmt.query_map(params![now, limit], map_identifier_ban_row)? {
                out.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, target_type, target_value, title, reason, created_at, expires_at, \
                        revoked_at, revoked_by, created_by \
                 FROM u_identifier_bans ORDER BY id DESC LIMIT ?1",
            )?;
            for row in stmt.query_map([limit], map_identifier_ban_row)? {
                out.push(row?);
            }
        }
        Ok(out)
    }

    pub fn record_user_device(
        &self,
        user_id: i32,
        ip: &str,
        resemara_id: &str,
        device_token: &str,
        device_name: &str,
    ) -> Result<()> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_user_device_history \
             (user_id, last_ip, resemara_id, device_token, device_name, first_seen_at, last_seen_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6) \
             ON CONFLICT(user_id, last_ip, resemara_id, device_token, device_name) \
             DO UPDATE SET last_seen_at = excluded.last_seen_at",
            params![
                user_id,
                ip.trim(),
                resemara_id.trim(),
                device_token.trim(),
                device_name.trim(),
                now
            ],
        )?;
        Ok(())
    }

    pub fn list_user_devices(&self, user_id: i32, limit: i64) -> Result<Vec<UserDeviceRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT user_id, last_ip, resemara_id, device_token, device_name, first_seen_at, last_seen_at \
             FROM u_user_device_history \
             WHERE user_id = ?1 ORDER BY last_seen_at DESC LIMIT ?2",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![user_id, limit], |r| {
            Ok(UserDeviceRecord {
                user_id: r.get(0)?,
                last_ip: r.get(1)?,
                resemara_id: r.get(2)?,
                device_token: r.get(3)?,
                device_name: r.get(4)?,
                first_seen_at: r.get(5)?,
                last_seen_at: r.get(6)?,
            })
        })? {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_moderation_audit_log(&self, limit: i64) -> Result<Vec<ModerationAuditEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, ts, actor, action, target_type, target_id, details_json \
             FROM u_moderation_audit_log ORDER BY id DESC LIMIT ?1",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map([limit], |r| {
            Ok(ModerationAuditEntry {
                id: r.get(0)?,
                ts: r.get(1)?,
                actor: r.get(2)?,
                action: r.get(3)?,
                target_type: r.get(4)?,
                target_id: r.get(5)?,
                details_json: r.get(6)?,
            })
        })? {
            out.push(row?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use idolfestive_protocol::{UserModel, UserStatus};
    use std::path::Path;

    fn seed_test_user(store: &UserDataStore, uid: i32) {
        let now = Utc::now().timestamp();
        let conn = store.conn.lock();
        conn.execute(
            "INSERT INTO u_users (user_id, status_json, model_json, love_panels_json, login_json, created_at, updated_at) \
             VALUES (?1, ?2, ?3, '[]', '{}', ?4, ?4)",
            params![
                uid,
                serde_json::to_string(&UserStatus::default()).unwrap(),
                serde_json::to_string(&UserModel::default()).unwrap(),
                now
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO u_authentication (user_id, authorization_key, session_key, authorization_count, command_id) \
             VALUES (?1, ?2, ?3, 1, 5)",
            params![uid, vec![1u8; 32], vec![2u8; 32]],
        )
        .unwrap();
    }

    #[test]
    fn ban_rotates_session_key_preserves_prev_key_and_unban_clears_it() {
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory db");
        let uid = 605_593_999;
        seed_test_user(&store, uid);

        let before = store.get_auth(uid).unwrap().unwrap();
        let ban = store
            .ban_account(
                uid,
                BAN_KIND_FULL,
                CAUTION_TYPE_RESTRICTION,
                CAUTION_SCENE_HOME,
                "Account Suspended",
                "Cheating in live show",
                Some(3600),
                "cli",
            )
            .expect("ban account");
        assert!(ban.expires_at.is_some());

        let after = store.get_auth(uid).unwrap().unwrap();
        assert_ne!(after.session_key, before.session_key);
        assert_eq!(after.prev_session_key.as_deref(), Some(before.session_key.as_slice()));

        let active = store.active_full_ban_for_user(uid).unwrap().expect("active ban");
        assert_eq!(active.reason, "Cheating in live show");
        assert!(store.list_users(10).unwrap()[0].is_banned);

        let revoked = store.unban_account(uid, "gui", "Appeal accepted").unwrap();
        assert_eq!(revoked, 1);
        assert!(store.active_full_ban_for_user(uid).unwrap().is_none());
        assert!(store.get_auth(uid).unwrap().unwrap().prev_session_key.is_none());
        assert!(!store.list_users(10).unwrap()[0].is_banned);
        assert_eq!(store.list_moderation_audit_log(10).unwrap().len(), 2);
    }

    #[test]
    fn identifier_ban_blocks_loopback_unless_explicitly_overridden() {
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory db");
        assert!(
            store
                .ban_identifier(IDENTIFIER_TYPE_IP, "127.0.0.1", "Test", "Test", None, "cli", false)
                .is_err()
        );
        let ban = store
            .ban_identifier(IDENTIFIER_TYPE_IP, "203.0.113.42", "Blocked IP", "Abuse", Some(600), "cli", false)
            .expect("ban non-loopback ip");
        assert!(
            store
                .active_identifier_ban(Some("203.0.113.42"), None, None)
                .unwrap()
                .is_some()
        );
        assert!(store.unban_identifier(ban.id, "cli").unwrap());
        assert!(
            store
                .active_identifier_ban(Some("203.0.113.42"), None, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn parses_duration_specs_cleanly() {
        assert_eq!(parse_duration_spec("permanent").unwrap(), None);
        assert_eq!(parse_duration_spec("30m").unwrap(), Some(1800));
        assert_eq!(parse_duration_spec("24h").unwrap(), Some(86_400));
        assert_eq!(parse_duration_spec("7d").unwrap(), Some(604_800));
        assert!(parse_duration_spec("invalid").is_err());
    }
}
