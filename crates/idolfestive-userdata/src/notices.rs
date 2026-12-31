use anyhow::{Context, Result, bail};
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::store::UserDataStore;

pub const POWERED_BY_BADGE: &str = "Powered by idolfestive";
pub const RULES_COMMUNITY_NOTICE_ID: i32 = 1000;

pub const NOTICE_CATEGORY_TEAM: i32 = 1;
pub const NOTICE_CATEGORY_SCOUT: i32 = 2;
pub const NOTICE_CATEGORY_EVENT: i32 = 3;
pub const NOTICE_CATEGORY_SHOP: i32 = 4;

pub const DEFAULT_GROUP_NAME: &str = "IdolFestive Private Server";
pub const DEFAULT_RULES_PLACEHOLDER: &str = "1. Be respectful to all players and staff.\n2. Do not abuse bugs, packet manipulation, or unauthorized automation.\n3. Keep your Transfer ID and password private.\n4. Server administrators may update these rules at any time.";
pub const DEFAULT_COMMUNITY_PLACEHOLDER: &str = "Join our community hub for server updates, event schedules, and player support:\n- Community Chat / Discord: (Add your invite link here)\n- Website / Status Page: (Add your server URL here)\n- Support Contact: (Add your staff contact or handle here)";

const KV_NOTICES_SEEDED_KEY: &str = "in_game_notices_seeded";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InGameNoticeProfile {
    pub group_name: String,
    pub rules_text: String,
    pub community_text: String,
    pub show_rules_notice: bool,
    pub updated_at: i64,
}

impl Default for InGameNoticeProfile {
    fn default() -> Self {
        Self {
            group_name: DEFAULT_GROUP_NAME.to_string(),
            rules_text: DEFAULT_RULES_PLACEHOLDER.to_string(),
            community_text: DEFAULT_COMMUNITY_PLACEHOLDER.to_string(),
            show_rules_notice: true,
            updated_at: Utc::now().timestamp(),
        }
    }
}

impl InGameNoticeProfile {
    pub fn effective_group_name(&self) -> &str {
        let trimmed = self.group_name.trim();
        if trimmed.is_empty() {
            DEFAULT_GROUP_NAME
        } else {
            trimmed
        }
    }

    pub fn badge_label(&self) -> &'static str {
        POWERED_BY_BADGE
    }

    pub fn to_in_game_notice(&self) -> InGameNoticeRecord {
        let group = self.effective_group_name();
        let rules = self.rules_text.trim();
        let community = self.community_text.trim();

        let mut sections = Vec::new();
        sections.push(format!("{group}\n[{POWERED_BY_BADGE}]"));
        if !rules.is_empty() {
            sections.push(format!("[Server Rules]\n{rules}"));
        }
        if !community.is_empty() {
            sections.push(format!("[Community]\n{community}"));
        }
        if rules.is_empty() && community.is_empty() {
            sections.push(
                "Configure your server rules and community links from the IdolFestive Desktop GUI or Web Admin panel."
                    .to_string(),
            );
        }

        InGameNoticeRecord {
            notice_id: RULES_COMMUNITY_NOTICE_ID,
            category: NOTICE_CATEGORY_TEAM,
            show_in_new: true,
            is_new: false,
            is_pinned: true,
            title: format!("{group} - Rules & Community [{POWERED_BY_BADGE}]"),
            detail_text: sections.join("\n\n"),
            published_at: self.updated_at.max(1_700_000_000),
            updated_at: self.updated_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InGameNoticeRecord {
    pub notice_id: i32,
    pub category: i32,
    pub show_in_new: bool,
    pub is_new: bool,
    pub is_pinned: bool,
    pub title: String,
    pub detail_text: String,
    pub published_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InGameNoticeInput {
    pub category: i32,
    pub show_in_new: bool,
    pub is_new: bool,
    pub is_pinned: bool,
    pub title: String,
    pub detail_text: String,
    pub published_at: Option<i64>,
}

pub fn notice_category_label(category: i32) -> &'static str {
    match category {
        NOTICE_CATEGORY_TEAM => "From the Team",
        NOTICE_CATEGORY_SCOUT => "Scout",
        NOTICE_CATEGORY_EVENT => "Event",
        NOTICE_CATEGORY_SHOP => "Shop",
        _ => "From the Team",
    }
}

/// Maps a notice tag category (`1..=4`) to its SIFAS `notice_lists` tab category (`2..=5`).
pub fn notice_primary_tab(category: i32) -> i32 {
    category.clamp(NOTICE_CATEGORY_TEAM, NOTICE_CATEGORY_SHOP) + 1
}

/// Escapes XML-significant characters so Unity's Jigbox `TextView.ParseText`
/// never logs character-reference errors on operator-authored notice text.
pub fn sanitize_jigbox_text(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len() + 16);
    for ch in normalized.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn validate_notice_input(input: &InGameNoticeInput) -> Result<(i32, String, String)> {
    let title = input.title.trim().replace("\r\n", " ").replace('\n', " ");
    if title.is_empty() {
        bail!("notice title cannot be empty");
    }
    if title.chars().count() > 120 {
        bail!("notice title must be 120 characters or fewer");
    }
    let detail = input.detail_text.replace("\r\n", "\n").trim().to_string();
    if detail.is_empty() {
        bail!("notice body cannot be empty");
    }
    if detail.chars().count() > 8000 {
        bail!("notice body must be 8000 characters or fewer");
    }
    let category = input.category.clamp(NOTICE_CATEGORY_TEAM, NOTICE_CATEGORY_SHOP);
    Ok((category, title, detail))
}

impl UserDataStore {
    pub(crate) fn init_in_game_notices_schema_and_seed(&self) -> Result<()> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS u_in_game_notice_profile (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 group_name TEXT NOT NULL,
                 rules_text TEXT NOT NULL,
                 community_text TEXT NOT NULL,
                 show_rules_notice INTEGER NOT NULL DEFAULT 1,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS u_in_game_notices (
                 notice_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 category INTEGER NOT NULL,
                 show_in_new INTEGER NOT NULL DEFAULT 1,
                 is_new INTEGER NOT NULL DEFAULT 0,
                 is_pinned INTEGER NOT NULL DEFAULT 0,
                 title TEXT NOT NULL,
                 detail_text TEXT NOT NULL,
                 published_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_u_in_game_notices_order
                 ON u_in_game_notices (is_pinned DESC, published_at DESC, notice_id DESC);",
        )?;

        conn.execute(
            "INSERT OR IGNORE INTO u_in_game_notice_profile \
             (id, group_name, rules_text, community_text, show_rules_notice, updated_at) \
             VALUES (1, ?1, ?2, ?3, 1, ?4)",
            params![
                DEFAULT_GROUP_NAME,
                DEFAULT_RULES_PLACEHOLDER,
                DEFAULT_COMMUNITY_PLACEHOLDER,
                now
            ],
        )?;

        let seeded: Option<String> = conn
            .query_row(
                "SELECT value_json FROM u_kv_state WHERE user_id = 0 AND namespace = 'system' AND state_key = ?1",
                params![KV_NOTICES_SEEDED_KEY],
                |r| r.get(0),
            )
            .optional()?;

        if seeded.is_none() {
            let defaults: &[(i32, i32, &str, &str, i64)] = &[
                (
                    1001,
                    NOTICE_CATEGORY_TEAM,
                    "Welcome to IdolFestive Private Server",
                    "Welcome to your private Love Live! School Idol Festival ALL STARS server powered by IdolFestive!\n\nAll core gameplay systems are available locally, including Live Shows, Training Camp, Card Practice, Accessory Workshop, Bond Boards, Bond Ranking, Daily Theater, Goal List missions, and Scouting.\n\nTips:\n- Open the IdolFestive Desktop GUI or Web Admin panel to manage notices, accounts, and Present Box gifts.\n- Use Title Screen -> Menu -> Data Link -> Transfer ID to move your account across devices.\n- Have fun playing SIFAS!",
                    1_700_000_000,
                ),
                (
                    1002,
                    NOTICE_CATEGORY_SCOUT,
                    "All-Stars Scouting and Limit Increase Info",
                    "All-Stars Scouting banners are open!\n\n- Pulling a duplicate card raises its Limit Increase level up to 5 and raises the member's Bond Level cap.\n- Duplicate copies of max-limit-broken (LB5) cards automatically convert into School Idol Radiance (R: 1, SR: 5, UR: 25).\n- You can also send Scouting Tickets or Star Gems anytime from the server admin panel.",
                    1_699_900_000,
                ),
                (
                    1003,
                    NOTICE_CATEGORY_EVENT,
                    "Daily, Weekly, and Free Goals + Daily Theater",
                    "Goal List missions and Daily Theater are now active!\n\n- Check the Goal List (clipboard icon on Home) to view Daily, Weekly, and Free goals and claim rewards.\n- Open Daily Theater (speech bubble icon on Home) to read archived skits featuring u's, Aqours, and Nijigasaki members.",
                    1_699_800_000,
                ),
                (
                    1004,
                    NOTICE_CATEGORY_SHOP,
                    "Item Exchange and Accessory Workshop",
                    "Visit the Shop and Accessory screens to strengthen your formations!\n\n- Level up accessories with Attribute Stickers or duplicate accessories.\n- Upgrade rarity with Attribute Pearls, or Disassemble unused accessories to earn Pearls.",
                    1_699_700_000,
                ),
            ];
            for &(id, category, title, detail, published_at) in defaults {
                conn.execute(
                    "INSERT OR IGNORE INTO u_in_game_notices \
                     (notice_id, category, show_in_new, is_new, is_pinned, title, detail_text, published_at, updated_at) \
                     VALUES (?1, ?2, 1, 0, 0, ?3, ?4, ?5, ?6)",
                    params![id, category, title, detail, published_at, now],
                )?;
            }
            conn.execute(
                "INSERT OR REPLACE INTO u_kv_state (user_id, namespace, state_key, value_json) VALUES (0, 'system', ?1, '1')",
                params![KV_NOTICES_SEEDED_KEY],
            )?;
        }
        Ok(())
    }

    pub fn get_notice_profile(&self) -> Result<InGameNoticeProfile> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT group_name, rules_text, community_text, show_rules_notice, updated_at \
                 FROM u_in_game_notice_profile WHERE id = 1",
                [],
                |r| {
                    Ok(InGameNoticeProfile {
                        group_name: r.get(0)?,
                        rules_text: r.get(1)?,
                        community_text: r.get(2)?,
                        show_rules_notice: r.get::<_, i64>(3)? != 0,
                        updated_at: r.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    pub fn save_notice_profile(
        &self,
        group_name: &str,
        rules_text: &str,
        community_text: &str,
        show_rules_notice: bool,
    ) -> Result<InGameNoticeProfile> {
        let group_clean = group_name.trim().replace("\r\n", " ").replace('\n', " ");
        if group_clean.chars().count() > 80 {
            bail!("group name must be 80 characters or fewer");
        }
        let rules_clean = rules_text.replace("\r\n", "\n").trim().to_string();
        if rules_clean.chars().count() > 4000 {
            bail!("rules text must be 4000 characters or fewer");
        }
        let community_clean = community_text.replace("\r\n", "\n").trim().to_string();
        if community_clean.chars().count() > 4000 {
            bail!("community text must be 4000 characters or fewer");
        }
        let now = Utc::now().timestamp();
        let final_group = if group_clean.is_empty() {
            DEFAULT_GROUP_NAME.to_string()
        } else {
            group_clean
        };

        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_in_game_notice_profile \
             (id, group_name, rules_text, community_text, show_rules_notice, updated_at) \
             VALUES (1, ?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(id) DO UPDATE SET \
               group_name = excluded.group_name, \
               rules_text = excluded.rules_text, \
               community_text = excluded.community_text, \
               show_rules_notice = excluded.show_rules_notice, \
               updated_at = excluded.updated_at",
            params![
                final_group,
                rules_clean,
                community_clean,
                if show_rules_notice { 1i64 } else { 0i64 },
                now
            ],
        )?;

        Ok(InGameNoticeProfile {
            group_name: final_group,
            rules_text: rules_clean,
            community_text: community_clean,
            show_rules_notice,
            updated_at: now,
        })
    }

    pub fn list_in_game_notices(&self) -> Result<Vec<InGameNoticeRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT notice_id, category, show_in_new, is_new, is_pinned, title, detail_text, published_at, updated_at \
             FROM u_in_game_notices \
             ORDER BY is_pinned DESC, published_at DESC, notice_id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(InGameNoticeRecord {
                notice_id: r.get(0)?,
                category: r.get(1)?,
                show_in_new: r.get::<_, i64>(2)? != 0,
                is_new: r.get::<_, i64>(3)? != 0,
                is_pinned: r.get::<_, i64>(4)? != 0,
                title: r.get(5)?,
                detail_text: r.get(6)?,
                published_at: r.get(7)?,
                updated_at: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_effective_in_game_notices(&self) -> Result<Vec<InGameNoticeRecord>> {
        let profile = self.get_notice_profile()?;
        let mut notices = Vec::new();
        if profile.show_rules_notice {
            notices.push(profile.to_in_game_notice());
        }
        notices.extend(self.list_in_game_notices()?);
        Ok(notices)
    }

    pub fn get_in_game_notice(&self, notice_id: i32) -> Result<Option<InGameNoticeRecord>> {
        if notice_id == RULES_COMMUNITY_NOTICE_ID {
            let profile = self.get_notice_profile()?;
            return Ok(Some(profile.to_in_game_notice()));
        }
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT notice_id, category, show_in_new, is_new, is_pinned, title, detail_text, published_at, updated_at \
             FROM u_in_game_notices WHERE notice_id = ?1",
            params![notice_id],
            |r| {
                Ok(InGameNoticeRecord {
                    notice_id: r.get(0)?,
                    category: r.get(1)?,
                    show_in_new: r.get::<_, i64>(2)? != 0,
                    is_new: r.get::<_, i64>(3)? != 0,
                    is_pinned: r.get::<_, i64>(4)? != 0,
                    title: r.get(5)?,
                    detail_text: r.get(6)?,
                    published_at: r.get(7)?,
                    updated_at: r.get(8)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn create_in_game_notice(&self, input: &InGameNoticeInput) -> Result<InGameNoticeRecord> {
        let (category, title, detail_text) = validate_notice_input(input)?;
        let now = Utc::now().timestamp();
        let published_at = input.published_at.unwrap_or(now);

        let conn = self.conn.lock();
        // Reserve 1000 for the dedicated Group / Rules & Community notice.
        let next_id: i32 = conn.query_row(
            "SELECT COALESCE(MAX(notice_id), 1000) + 1 FROM u_in_game_notices",
            [],
            |r| r.get(0),
        )?;
        let notice_id = next_id.max(1001);
        conn.execute(
            "INSERT INTO u_in_game_notices \
             (notice_id, category, show_in_new, is_new, is_pinned, title, detail_text, published_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                notice_id,
                category,
                if input.show_in_new { 1i64 } else { 0i64 },
                if input.is_new { 1i64 } else { 0i64 },
                if input.is_pinned { 1i64 } else { 0i64 },
                title,
                detail_text,
                published_at,
                now
            ],
        )?;

        Ok(InGameNoticeRecord {
            notice_id,
            category,
            show_in_new: input.show_in_new,
            is_new: input.is_new,
            is_pinned: input.is_pinned,
            title,
            detail_text,
            published_at,
            updated_at: now,
        })
    }

    pub fn update_in_game_notice(
        &self,
        notice_id: i32,
        input: &InGameNoticeInput,
    ) -> Result<InGameNoticeRecord> {
        if notice_id == RULES_COMMUNITY_NOTICE_ID {
            bail!("use the Rules and Community settings section to edit the dedicated group notice");
        }
        let (category, title, detail_text) = validate_notice_input(input)?;
        let now = Utc::now().timestamp();

        let conn = self.conn.lock();
        let existing_published: Option<i64> = conn
            .query_row(
                "SELECT published_at FROM u_in_game_notices WHERE notice_id = ?1",
                params![notice_id],
                |r| r.get(0),
            )
            .optional()?;
        let published_at = input
            .published_at
            .or(existing_published)
            .with_context(|| format!("notice #{notice_id} not found"))?;

        let updated = conn.execute(
            "UPDATE u_in_game_notices \
             SET category = ?1, show_in_new = ?2, is_new = ?3, is_pinned = ?4, \
                 title = ?5, detail_text = ?6, published_at = ?7, updated_at = ?8 \
             WHERE notice_id = ?9",
            params![
                category,
                if input.show_in_new { 1i64 } else { 0i64 },
                if input.is_new { 1i64 } else { 0i64 },
                if input.is_pinned { 1i64 } else { 0i64 },
                title,
                detail_text,
                published_at,
                now,
                notice_id
            ],
        )?;
        if updated == 0 {
            bail!("notice #{notice_id} not found");
        }

        Ok(InGameNoticeRecord {
            notice_id,
            category,
            show_in_new: input.show_in_new,
            is_new: input.is_new,
            is_pinned: input.is_pinned,
            title,
            detail_text,
            published_at,
            updated_at: now,
        })
    }

    pub fn delete_in_game_notice(&self, notice_id: i32) -> Result<bool> {
        if notice_id == RULES_COMMUNITY_NOTICE_ID {
            bail!("cannot delete the dedicated Rules and Community notice; disable it instead");
        }
        let conn = self.conn.lock();
        let deleted = conn.execute(
            "DELETE FROM u_in_game_notices WHERE notice_id = ?1",
            params![notice_id],
        )?;
        Ok(deleted > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_crud_profile_and_jigbox_sanitization() {
        let db_path = std::env::temp_dir().join(format!(
            "idolfestive_notices_test_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&db_path);

        {
            let store = UserDataStore::open(&db_path).expect("open store");
            let profile = store.get_notice_profile().expect("default profile");
            assert_eq!(profile.badge_label(), POWERED_BY_BADGE);
            assert!(profile.show_rules_notice);

            let initial = store.list_in_game_notices().expect("seeded notices");
            assert_eq!(initial.len(), 4);

            // Create
            let created = store
                .create_in_game_notice(&InGameNoticeInput {
                    category: NOTICE_CATEGORY_EVENT,
                    show_in_new: true,
                    is_new: true,
                    is_pinned: true,
                    title: "Weekend SBL & Bonus Drop".to_string(),
                    detail_text: "Score > 1,000,000 for bonus rewards & medals!".to_string(),
                    published_at: None,
                })
                .expect("create notice");
            assert!(created.notice_id >= 1005);
            assert!(created.is_pinned);

            // Edit
            let updated = store
                .update_in_game_notice(
                    created.notice_id,
                    &InGameNoticeInput {
                        category: NOTICE_CATEGORY_SCOUT,
                        show_in_new: false,
                        is_new: false,
                        is_pinned: false,
                        title: "Updated Scout Banner".to_string(),
                        detail_text: "Festival & Party scouting active.".to_string(),
                        published_at: None,
                    },
                )
                .expect("update notice");
            assert_eq!(updated.category, NOTICE_CATEGORY_SCOUT);
            assert_eq!(updated.title, "Updated Scout Banner");
            assert!(!updated.show_in_new);

            // Update branding profile
            let saved_profile = store
                .save_notice_profile(
                    "Otonokizaka Community",
                    "1. Be kind.\n2. Have fun.",
                    "Discord: discord.gg/example",
                    true,
                )
                .expect("save profile");
            assert_eq!(saved_profile.group_name, "Otonokizaka Community");
            let rules_notice = saved_profile.to_in_game_notice();
            assert_eq!(rules_notice.notice_id, RULES_COMMUNITY_NOTICE_ID);
            assert!(rules_notice.title.contains("Otonokizaka Community"));
            assert!(rules_notice.title.contains(POWERED_BY_BADGE));
            assert!(rules_notice.detail_text.contains("[Powered by idolfestive]"));
            assert!(rules_notice.detail_text.contains("1. Be kind."));
            assert!(rules_notice.detail_text.contains("discord.gg/example"));

            let effective = store
                .list_effective_in_game_notices()
                .expect("effective notices");
            assert_eq!(effective[0].notice_id, RULES_COMMUNITY_NOTICE_ID);

            // Delete all custom notices and verify they do NOT resurrect on reopen.
            for n in store.list_in_game_notices().unwrap() {
                assert!(store.delete_in_game_notice(n.notice_id).unwrap());
            }
            assert!(store.list_in_game_notices().unwrap().is_empty());
        }

        // Reopen store: deleted notices must stay deleted.
        {
            let store = UserDataStore::open(&db_path).expect("reopen store");
            assert!(store.list_in_game_notices().unwrap().is_empty());
            let profile = store.get_notice_profile().unwrap();
            assert_eq!(profile.group_name, "Otonokizaka Community");
        }

        assert_eq!(
            sanitize_jigbox_text("Rules & Info <A> -> B"),
            "Rules &amp; Info &lt;A&gt; -&gt; B"
        );
        let _ = std::fs::remove_file(&db_path);
    }
}
