use anyhow::Result;
use chrono::Utc;
use idolfestive_core::enums::*;
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::*;
use idolfestive_userdata::UserDataStore;
use serde_json::json;
use std::sync::atomic::{AtomicI64, Ordering};

static NEXT_TRIGGER_ID: AtomicI64 = AtomicI64::new(0);

/// Monotonically increasing unique ID for `UserInfoTrigger*` entries so multiple
/// triggers emitted within the same RPC never collide on key.
pub fn next_trigger_id() -> i64 {
    let now_ns = Utc::now()
        .timestamp_nanos_opt()
        .unwrap_or_else(|| Utc::now().timestamp_millis() * 1_000_000);
    let mut prev = NEXT_TRIGGER_ID.load(Ordering::Relaxed);
    loop {
        let next = if now_ns > prev { now_ns } else { prev + 1 };
        match NEXT_TRIGGER_ID.compare_exchange_weak(
            prev,
            next,
            Ordering::SeqCst,
            Ordering::Relaxed,
        ) {
            Ok(_) => return next,
            Err(actual) => prev = actual,
        }
    }
}

/// Official SIFAS center bond bonus table (matches Go `klab/bond.go`).
pub fn center_bond_gain_based_on_bond_gain(base_gain: i32) -> i32 {
    if base_gain < 9 {
        0
    } else if base_gain == 9 {
        3
    } else if base_gain <= 13 {
        4
    } else if base_gain <= 16 {
        6
    } else if base_gain <= 24 {
        9
    } else {
        14
    }
}

/// Returns true for unique unlock rewards that Go `user_present.AddPresent`
/// grants directly into `UserModel` instead of placing in the Present Box
/// (Bond Episodes, Side Episodes, Voices, Costumes, Custom Backgrounds).
pub fn is_unique_direct_reward(locale: &LocaleContext, content_type: i32) -> bool {
    locale.masterdata.is_unique_content_type(content_type)
        && content_type != CONTENT_TYPE_EMBLEM
}

/// Grants unique unlocks directly to `UserModel` (idempotently without resetting `is_new`),
/// and delivers stackable items / emblems to the Present Box.
pub fn deliver_reward_or_present(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
    content: Content,
    present_title: &str,
    expire_days: i64,
) -> Result<()> {
    if content.content_amount <= 0 && !is_unique_direct_reward(locale, content.content_type) {
        return Ok(());
    }
    if is_unique_direct_reward(locale, content.content_type) {
        grant_content(store, locale, user_id, model, content)?;
    } else {
        store.add_present(user_id, content, present_title, expire_days)?;
    }
    Ok(())
}

/// Returns the School Idol Radiance (`m_grade_upper` id 1800) reward granted when a
/// max-limit-broken (grade 5) duplicate card is acquired (R = 1, SR = 5, UR = 25).
pub fn card_radiance_reward(locale: &LocaleContext, card_id: i32) -> Content {
    let amount = match locale
        .masterdata
        .cards
        .get(&card_id)
        .map(|c| c.card_rarity_type)
    {
        Some(CARD_RARITY_TYPE_U_RARE) => 25,
        Some(CARD_RARITY_TYPE_S_RARE) => 5,
        _ => 1,
    };
    Content {
        content_type: CONTENT_TYPE_GRADE_UPPER,
        content_id: 1800,
        content_amount: amount,
    }
}

/// Grants a `Content` item to a user's `UserModel` and persistent inventory.
pub fn grant_content(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
    content: Content,
) -> Result<()> {
    let now = Utc::now().timestamp();
    match content.content_type {
        CONTENT_TYPE_SNS_COIN => {
            model.user_status.free_sns_coin = model
                .user_status
                .free_sns_coin
                .saturating_add(content.content_amount);
        }
        CONTENT_TYPE_GAME_MONEY => {
            model.user_status.game_money = model
                .user_status
                .game_money
                .saturating_add(content.content_amount);
        }
        CONTENT_TYPE_CARD_EXP => {
            model.user_status.card_exp = model
                .user_status
                .card_exp
                .saturating_add(content.content_amount);
        }
        CONTENT_TYPE_SUBSCRIPTION_COIN => {
            model.user_status.subscription_coin = model
                .user_status
                .subscription_coin
                .saturating_add(content.content_amount);
        }
        CONTENT_TYPE_CARD => {
            let copies = content.content_amount.clamp(1, 6);
            for _ in 0..copies {
                if let Some(existing) = model.user_card_by_card_id.get_mut(&content.content_id) {
                    if existing.grade < CARD_MAX_GRADE {
                        existing.grade += 1;
                    } else {
                        // Max-grade duplicate cards convert to School Idol Radiance (m_grade_upper id 1800).
                        let reward = card_radiance_reward(locale, content.content_id);
                        let next_amt = store.add_content(user_id, reward)?;
                        sync_content_into_model(
                            model,
                            reward.content_type,
                            reward.content_id,
                            next_amt,
                        );
                    }
                } else {
                    let max_free = locale
                        .masterdata
                        .cards
                        .get(&content.content_id)
                        .map(|c| c.passive_skill_slot)
                        .unwrap_or(1);
                    model.user_card_by_card_id.insert(
                        content.content_id,
                        UserCard {
                            card_master_id: content.content_id,
                            level: 1,
                            max_free_passive_skill: max_free,
                            active_skill_level: 1,
                            passive_skill_a_level: 1,
                            passive_skill_b_level: 1,
                            passive_skill_c_level: 1,
                            acquired_at: now as i32,
                            is_new: true,
                            ..Default::default()
                        },
                    );
                }
            }
        }
        CONTENT_TYPE_SUIT => {
            if !model.user_suit_by_suit_id.contains_key(&content.content_id) {
                model.user_suit_by_suit_id.insert(
                    content.content_id,
                    UserSuit {
                        suit_master_id: content.content_id,
                        is_new: true,
                    },
                );
            }
        }
        CONTENT_TYPE_VOICE => {
            if !model.user_voice_by_voice_id.contains_key(&content.content_id) {
                model.user_voice_by_voice_id.insert(
                    content.content_id,
                    UserVoice {
                        navi_voice_master_id: content.content_id,
                        is_new: true,
                    },
                );
            }
        }
        CONTENT_TYPE_EMBLEM => {
            if !model.user_emblem_by_emblem_id.contains_key(&content.content_id) {
                model.user_emblem_by_emblem_id.insert(
                    content.content_id,
                    UserEmblem {
                        emblem_m_id: content.content_id,
                        is_new: true,
                        emblem_param: None,
                        acquired_at: now,
                    },
                );
            }
        }
        CONTENT_TYPE_CUSTOM_BACKGROUND => {
            if !model
                .user_custom_background_by_id
                .contains_key(&content.content_id)
            {
                model.user_custom_background_by_id.insert(
                    content.content_id,
                    UserCustomBackground {
                        custom_background_master_id: content.content_id,
                        is_new: true,
                    },
                );
            }
        }
        CONTENT_TYPE_STORY_SIDE => {
            if !model
                .user_story_side_by_id
                .contains_key(&content.content_id)
            {
                model.user_story_side_by_id.insert(
                    content.content_id,
                    UserStorySide {
                        story_side_master_id: content.content_id,
                        is_new: true,
                        acquired_at: now,
                    },
                );
            }
        }
        CONTENT_TYPE_STORY_MEMBER => {
            if !model
                .user_story_member_by_id
                .contains_key(&content.content_id)
            {
                model.user_story_member_by_id.insert(
                    content.content_id,
                    UserStoryMember {
                        story_member_master_id: content.content_id,
                        is_new: true,
                        acquired_at: now,
                    },
                );
            }
        }
        CONTENT_TYPE_ACCESSORY => {
            let count = content.content_amount.clamp(1, 50);
            let base_id = Utc::now().timestamp_nanos_opt().unwrap_or(now * 1_000_000);
            let meta = locale.masterdata.accessories.get(&content.content_id);
            let attr = meta.map(|a| a.attribute).unwrap_or(1);
            let grade0 = meta.and_then(|a| a.grades.first());
            let skill1 = grade0.and_then(|g| g.passive_skill_1_master_id);
            let skill2 = grade0.and_then(|g| g.passive_skill_2_master_id);
            for offset in 0..count {
                let mut acc_id = base_id.saturating_add(offset as i64);
                while model.user_accessory_by_user_accessory_id.contains_key(&acc_id) {
                    acc_id = acc_id.saturating_add(1);
                }
                model.user_accessory_by_user_accessory_id.insert(
                    acc_id,
                    UserAccessory {
                        user_accessory_id: acc_id,
                        accessory_master_id: content.content_id,
                        level: 1,
                        exp: 0,
                        grade: 0,
                        attribute: attr,
                        passive_skill_1_id: skill1,
                        passive_skill_1_level: skill1.map(|_| 1),
                        passive_skill_2_id: skill2,
                        passive_skill_2_level: skill2.map(|_| 1),
                        is_lock: false,
                        is_new: true,
                        acquired_at: now,
                    },
                );
            }
        }
        _ => {
            let next_amt = store.add_content(user_id, content)?;
            sync_content_into_model(model, content.content_type, content.content_id, next_amt);
        }
    }
    Ok(())
}

pub fn sync_content_into_model(
    model: &mut UserModel,
    content_type: i32,
    content_id: i32,
    amount: i32,
) {
    match content_type {
        CONTENT_TYPE_GACHA_TICKET => {
            model.user_gacha_ticket_by_ticket_id.insert(
                content_id,
                UserGachaTicket {
                    ticket_master_id: content_id,
                    normal_amount: amount,
                    apple_amount: 0,
                    google_amount: 0,
                },
            );
        }
        CONTENT_TYPE_RECOVERY_LP => {
            model.user_recovery_lp_by_id.insert(
                content_id,
                UserRecoveryLp {
                    recovery_lp_master_id: content_id,
                    amount,
                },
            );
        }
        CONTENT_TYPE_RECOVERY_AP => {
            model.user_recovery_ap_by_id.insert(
                content_id,
                UserRecoveryAp {
                    recovery_ap_master_id: content_id,
                    amount,
                },
            );
        }
        CONTENT_TYPE_LIVE_SKIP_TICKET => {
            model.user_live_skip_ticket_by_id.insert(
                content_id,
                UserLiveSkipTicket {
                    ticket_master_id: content_id,
                    amount,
                },
            );
        }
        CONTENT_TYPE_TRAINING_MATERIAL => {
            model.user_training_material_by_item_id.insert(
                content_id,
                UserTrainingMaterial {
                    training_material_master_id: content_id,
                    amount,
                },
            );
        }
        CONTENT_TYPE_GRADE_UPPER => {
            model.user_grade_up_item_by_item_id.insert(
                content_id,
                UserGradeUpItem {
                    item_master_id: content_id,
                    amount,
                },
            );
        }
        CONTENT_TYPE_LESSON_ENHANCING_ITEM => {
            model.user_lesson_enhancing_item_by_item_id.insert(
                content_id,
                UserLessonEnhancingItem {
                    enhancing_item_id: content_id,
                    amount,
                },
            );
        }
        CONTENT_TYPE_ACCESSORY_LEVEL_UP => {
            model.user_accessory_level_up_item_by_id.insert(
                content_id,
                UserAccessoryLevelUpItem {
                    accessory_level_up_item_master_id: content_id,
                    amount,
                },
            );
        }
        CONTENT_TYPE_ACCESSORY_RARITY_UP => {
            model.user_accessory_rarity_up_item_by_id.insert(
                content_id,
                UserAccessoryRarityUpItem {
                    accessory_rarity_up_item_master_id: content_id,
                    amount,
                },
            );
        }
        CONTENT_TYPE_GACHA_POINT => {
            model.user_gacha_point_by_point_id.insert(
                content_id,
                json!({
                    "point_master_id": content_id,
                    "amount": amount
                }),
            );
        }
        CONTENT_TYPE_EXCHANGE_EVENT_POINT => {
            model.user_exchange_event_point_by_id.insert(
                content_id,
                json!({
                    "amount": amount
                }),
            );
        }
        CONTENT_TYPE_EVENT_MARATHON_BOOSTER => {
            model.user_event_marathon_booster_by_id.insert(
                content_id,
                json!({
                    "event_item_id": content_id,
                    "amount": amount
                }),
            );
        }
        CONTENT_TYPE_RECOVERY_TOWER_CARD_USED_COUNT => {
            model
                .user_recovery_tower_card_used_count_item_by_recovery_tower_card_used_count_item_master_id
                .insert(
                    content_id,
                    json!({
                        "recovery_tower_card_used_count_item_master_id": content_id,
                        "amount": amount
                    }),
                );
        }
        CONTENT_TYPE_MEMBER_GUILD_SUPPORT => {
            model.user_member_guild_support_item_by_id.insert(
                content_id,
                json!({
                    "support_item_id": content_id,
                    "amount": amount,
                    "support_item_reset_at": (Utc::now().timestamp() + 86_400 * 7) as i32
                }),
            );
        }
        CONTENT_TYPE_STORY_EVENT_UNLOCK => {
            model.user_story_event_unlock_item_by_id.insert(
                content_id,
                UserStoryEventUnlockItem {
                    story_event_unlock_item_master_id: content_id,
                    amount,
                },
            );
        }
        _ => {}
    }
}

pub fn add_user_exp(locale: &LocaleContext, model: &mut UserModel, delta_exp: i32) {
    if delta_exp <= 0 {
        return;
    }
    model.user_status.exp = model.user_status.exp.saturating_add(delta_exp);
    while model.user_status.rank < locale.masterdata.user_rank_max {
        let next_rank = model.user_status.rank + 1;
        if let Some(info) = locale.masterdata.user_ranks.get(&next_rank)
            && model.user_status.exp >= info.exp
        {
            model.user_status.rank = next_rank;
            model.user_status.max_friend_num = info.friend_limit;
            continue;
        }
        break;
    }
}

pub fn love_level_from_love_point(locale: &LocaleContext, point: i32) -> i32 {
    let levels = &locale.masterdata.member_love_levels;
    if levels.len() <= 1 {
        return 1;
    }
    let mut best = 1i32;
    for (lvl, &req_pts) in levels.iter().enumerate().skip(1) {
        if point >= req_pts {
            best = lvl as i32;
        } else {
            break;
        }
    }
    best
}

pub fn love_point_for_love_level(locale: &LocaleContext, level: i32) -> i32 {
    let levels = &locale.masterdata.member_love_levels;
    if levels.len() <= 1 {
        return 0;
    }
    let max_lvl = (levels.len() - 1) as i32;
    let clamped = level.clamp(1, max_lvl) as usize;
    levels[clamped]
}

/// Increases a member's Bond Level cap by `delta_levels`, storing the exact
/// `m_member_love_level.love_point` threshold in `UserMember.love_point_limit`
/// and returning `(before_love_level_limit, after_love_level_limit)`.
pub fn increase_member_love_level_limit(
    locale: &LocaleContext,
    model: &mut UserModel,
    member_id: i32,
    delta_levels: i32,
) -> (i32, i32) {
    let max_lvl = locale.masterdata.member_love_levels.len().saturating_sub(1).max(1) as i32;
    if let Some(member) = model.user_member_by_member_id.get_mut(&member_id) {
        let before = love_level_from_love_point(locale, member.love_point_limit);
        let after = (before.saturating_add(delta_levels.max(0))).clamp(1, max_lvl);
        member.love_point_limit = love_point_for_love_level(locale, after);
        (before, after)
    } else {
        let before = 1;
        let after = (before + delta_levels.max(0)).clamp(1, max_lvl);
        (before, after)
    }
}

/// Repairs any `UserMember.love_point_limit` that is not an exact threshold in
/// `m_member_love_level` (for example, corrupted values produced by adding level
/// deltas directly to point totals). Unity's `UserProfileDM+MemberCellVO..ctor`
/// calls `Enumerable.First()` on exact `love_point` matches and throws if a
/// member's `love_point_limit` is not in `m_member_love_level`.
pub fn repair_member_love_point_limits(locale: &LocaleContext, model: &mut UserModel) -> bool {
    let levels = &locale.masterdata.member_love_levels;
    if levels.len() <= 1 {
        return false;
    }
    let valid_slice = &levels[1..];
    let mut changed = false;
    for member in model.user_member_by_member_id.map.values_mut().flatten() {
        if !valid_slice.contains(&member.love_point_limit) {
            let snapped = valid_slice
                .iter()
                .copied()
                .find(|&pt| pt >= member.love_point_limit)
                .unwrap_or_else(|| *valid_slice.last().unwrap_or(&0));
            member.love_point_limit = snapped;
            changed = true;
        }
    }
    changed
}

/// Consumes or restores LP against `live_point_broken` / `live_point_full_at`
/// matching SIFAS LP mechanics (4 minutes per LP recovery).
pub fn add_user_lp(locale: &LocaleContext, model: &mut UserModel, delta_lp: i32) {
    if delta_lp == 0 {
        return;
    }
    let now = Utc::now().timestamp();
    let max_lp = locale
        .masterdata
        .user_ranks
        .get(&model.user_status.rank)
        .map(|r| r.max_lp)
        .unwrap_or(100)
        .max(1);
    let recover_sec = 240i64;
    let current_natural = if model.user_status.live_point_full_at <= now {
        max_lp
    } else {
        let missing = (model.user_status.live_point_full_at - now + recover_sec - 1) / recover_sec;
        (max_lp - missing as i32).max(0)
    };
    let total_lp = current_natural + model.user_status.live_point_broken.max(0);
    let next_total = (total_lp + delta_lp).max(0);
    if next_total >= max_lp {
        model.user_status.live_point_full_at = now;
        model.user_status.live_point_broken = next_total - max_lp;
    } else {
        model.user_status.live_point_broken = 0;
        let missing = (max_lp - next_total) as i64;
        model.user_status.live_point_full_at = now + missing * recover_sec;
    }
}

fn ensure_member_unique_bond_unlocks(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
    member_id: i32,
    love_level: i32,
) -> bool {
    let mut changed = false;
    let now = Utc::now().timestamp();

    // 1. Unlock all Bond Episodes (`m_story_member`) whose required `love_level` is reached.
    for story in locale.masterdata.story_members.values() {
        if story.member_m_id == member_id
            && story.love_level <= love_level
            && !model.user_story_member_by_id.contains_key(&story.id)
        {
            model.user_story_member_by_id.insert(
                story.id,
                UserStoryMember {
                    story_member_master_id: story.id,
                    is_new: true,
                    acquired_at: now,
                },
            );
            changed = true;
        }
    }

    // 2. Backfill any unique direct Bond Level rewards (voices, suits, backgrounds, bond stories)
    //    across 1..=love_level so upgraded/existing saves never remain missing unlocks.
    if let Some(master_member) = locale.masterdata.members.get(&member_id) {
        for lvl in 1..=love_level {
            if let Some(rewards) = master_member.love_level_rewards.get(&lvl) {
                for r in rewards {
                    if !is_unique_direct_reward(locale, r.content_type) {
                        continue;
                    }
                    let already_owned = match r.content_type {
                        CONTENT_TYPE_STORY_MEMBER => {
                            model.user_story_member_by_id.contains_key(&r.content_id)
                        }
                        CONTENT_TYPE_VOICE => {
                            model.user_voice_by_voice_id.contains_key(&r.content_id)
                        }
                        CONTENT_TYPE_SUIT => {
                            model.user_suit_by_suit_id.contains_key(&r.content_id)
                        }
                        CONTENT_TYPE_CUSTOM_BACKGROUND => model
                            .user_custom_background_by_id
                            .contains_key(&r.content_id),
                        CONTENT_TYPE_STORY_SIDE => {
                            model.user_story_side_by_id.contains_key(&r.content_id)
                        }
                        _ => true,
                    };
                    if !already_owned {
                        let _ = grant_content(
                            store,
                            locale,
                            user_id,
                            model,
                            Content {
                                content_type: r.content_type,
                                content_id: r.content_id,
                                content_amount: r.content_amount.max(1),
                            },
                        );
                        changed = true;
                    }
                }
            }
        }
    }

    // 3. Reaching Bond Lv. 10 unlocks Idol Channels (`UNLOCK_SCENE_TYPE_MEMBER_GUILD`).
    if love_level >= 10
        && !model
            .user_unlock_scenes_by_enum
            .contains_key(&UNLOCK_SCENE_TYPE_MEMBER_GUILD)
    {
        model.user_unlock_scenes_by_enum.insert(
            UNLOCK_SCENE_TYPE_MEMBER_GUILD,
            UserUnlockScene {
                unlock_scene_type: UNLOCK_SCENE_TYPE_MEMBER_GUILD,
                status: UNLOCK_SCENE_STATUS_OPEN,
            },
        );
        changed = true;
    }

    changed
}

/// Synchronizes Bond Level, Bond Episodes (`m_story_member`), unique Bond Level rewards
/// (voices/costumes/backgrounds), and Bond Lv. 10 Idol Channels unlock for every member on an
/// account. Safe and idempotent to call on login, bootstrap, and profile fetches.
pub fn sync_member_bond_unlocks(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
) -> bool {
    let mut changed = false;
    let member_snapshots: Vec<(i32, i32, i32)> = model
        .user_member_by_member_id
        .map
        .iter()
        .filter_map(|(&mid, opt)| opt.as_ref().map(|m| (mid, m.love_point, m.love_level)))
        .collect();

    for (mid, love_point, cur_level) in member_snapshots {
        let computed = love_level_from_love_point(locale, love_point).max(cur_level);
        if computed != cur_level
            && let Some(m) = model.user_member_by_member_id.get_mut(&mid)
        {
            m.love_level = computed;
            changed = true;
        }
        if ensure_member_unique_bond_unlocks(store, locale, user_id, model, mid, computed) {
            changed = true;
        }
    }

    changed
}

/// Adds Bond Points to `member_id` (capped at `love_point_limit`), grants newly reached
/// `m_member_love_level_reward` entries (Bond Episodes / voices directly, stackable rewards to
/// Present Box), unlocks next Bond Board trigger if eligible, and returns the actual Bond Points
/// added. Matches Go `user_member/add_member_love_point.go`.
pub fn add_member_love_point(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
    panels: &[MemberLovePanel],
    member_id: i32,
    delta: i32,
) -> i32 {
    if delta <= 0 {
        return 0;
    }
    let Some((added, old_level, new_level)) =
        model.user_member_by_member_id.get_mut(&member_id).map(|member| {
            let capped_delta = delta.min(member.love_point_limit.saturating_sub(member.love_point).max(0));
            let old_lvl = member.love_level;
            member.love_point = member.love_point.saturating_add(capped_delta);
            let computed_lvl = love_level_from_love_point(locale, member.love_point).max(old_lvl);
            member.love_level = computed_lvl;
            (capped_delta, old_lvl, computed_lvl)
        })
    else {
        return 0;
    };

    if new_level > old_level {
        if let Some(master_member) = locale.masterdata.members.get(&member_id) {
            for lvl in (old_level + 1)..=new_level {
                if let Some(rewards) = master_member.love_level_rewards.get(&lvl) {
                    let title = format!("Bond Lv. {} Reward", lvl);
                    for r in rewards {
                        let _ = deliver_reward_or_present(
                            store,
                            locale,
                            user_id,
                            model,
                            Content {
                                content_type: r.content_type,
                                content_id: r.content_id,
                                content_amount: r.content_amount.max(1),
                            },
                            &title,
                            90,
                        );
                    }
                }
            }
        }

        let trigger_id = next_trigger_id();
        model
            .user_info_trigger_member_love_level_up_by_trigger_id
            .insert(
                trigger_id,
                json!({
                    "trigger_id": trigger_id,
                    "member_master_id": member_id,
                    "before_love_level": new_level - 1
                }),
            );

        // If the member has completed a 5-cell Bond Board and just crossed the next board's
        // required Bond Level, emit the `MEMBER_LOVE_PANEL_NEW` trigger (Go `UnlockNewLovePanel`).
        if let Some(panel) = panels.iter().find(|p| p.member_id == member_id) {
            let unlock_count = panel.member_love_panel_cell_ids.0.len();
            if unlock_count > 0
                && unlock_count % 5 == 0
                && let Some(&last_cell) = panel.member_love_panel_cell_ids.0.last()
                && let Some(cell_meta) = locale.masterdata.member_love_panel_cells.get(&last_cell)
                && let Some(master_panel) = locale
                    .masterdata
                    .member_love_panels
                    .get(&cell_meta.member_love_panel_master_id)
                && let Some(next_id) = master_panel.next_panel_id
                && let Some(next_panel) = locale.masterdata.member_love_panels.get(&next_id)
                && next_panel.love_level_master_love_level <= new_level
                && next_panel.love_level_master_love_level > old_level
            {
                let panel_trigger_id = next_trigger_id();
                model.user_info_trigger_basic_by_trigger_id.insert(
                    panel_trigger_id,
                    json!({
                        "trigger_id": panel_trigger_id,
                        "info_trigger_type": INFO_TRIGGER_TYPE_MEMBER_LOVE_PANEL_NEW,
                        "param_int": next_id
                    }),
                );
            }
        }
    }

    ensure_member_unique_bond_unlocks(store, locale, user_id, model, member_id, new_level);

    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use idolfestive_core::{DataSourceMode, RegionInitMode, ResolvedPaths, RuntimeConfig};
    use idolfestive_gamedata::LocaleRegistry;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    fn load_real_en_locale() -> Option<std::sync::Arc<LocaleContext>> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .to_path_buf();
        let paths = ResolvedPaths::resolve(&root, None, DataSourceMode::Auto).ok()?;
        let versions = HashMap::from([("gl".to_string(), "test-en".to_string())]);
        let registry =
            LocaleRegistry::load_for(&paths, &versions, false, RegionInitMode::EnOnly).ok()?;
        registry.locales.get("en").cloned()
    }

    #[test]
    fn sync_content_into_model_populates_event_and_gacha_stackable_maps() {
        let mut model = UserModel::default();
        sync_content_into_model(&mut model, CONTENT_TYPE_GACHA_POINT, 2, 250);
        sync_content_into_model(&mut model, CONTENT_TYPE_EXCHANGE_EVENT_POINT, 22001, 5000);
        sync_content_into_model(&mut model, CONTENT_TYPE_EVENT_MARATHON_BOOSTER, 26001, 10);
        sync_content_into_model(
            &mut model,
            CONTENT_TYPE_RECOVERY_TOWER_CARD_USED_COUNT,
            24001,
            5,
        );
        sync_content_into_model(&mut model, CONTENT_TYPE_MEMBER_GUILD_SUPPORT, 27002, 3);

        assert_eq!(
            model.user_gacha_point_by_point_id.get(&2).and_then(|v| v["amount"].as_i64()),
            Some(250)
        );
        assert_eq!(
            model
                .user_exchange_event_point_by_id
                .get(&22001)
                .and_then(|v| v["amount"].as_i64()),
            Some(5000)
        );
        assert_eq!(
            model
                .user_event_marathon_booster_by_id
                .get(&26001)
                .and_then(|v| v["amount"].as_i64()),
            Some(10)
        );
        assert_eq!(
            model
                .user_recovery_tower_card_used_count_item_by_recovery_tower_card_used_count_item_master_id
                .get(&24001)
                .and_then(|v| v["amount"].as_i64()),
            Some(5)
        );
        assert_eq!(
            model
                .user_member_guild_support_item_by_id
                .get(&27002)
                .and_then(|v| v["amount"].as_i64()),
            Some(3)
        );
    }

    #[test]
    fn grant_content_handles_card_limit_breaks_radiance_1800_and_multi_accessories() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory sqlite");
        let cfg = RuntimeConfig::default();
        let (uid, _) = store
            .create_new_account(&locale, &cfg, Some(605_593_147), "")
            .expect("create account");
        let (mut model, _) = store
            .load_user_model(uid)
            .expect("load model")
            .expect("user model exists");

        // Pick a real card not yet owned or start cleanly with 7 copies across two grants
        // (1st copy unlocks at grade 0, next 5 raise to grade 5, 7th overflows to Radiance 1800).
        let card_id = *locale
            .masterdata
            .cards
            .keys()
            .find(|id| !model.user_card_by_card_id.contains_key(id))
            .expect("at least one unowned master card");

        grant_content(
            &store,
            &locale,
            uid,
            &mut model,
            Content {
                content_type: CONTENT_TYPE_CARD,
                content_id: card_id,
                content_amount: 6,
            },
        )
        .expect("grant 6 copies");
        assert_eq!(
            model.user_card_by_card_id.get(&card_id).map(|c| c.grade),
            Some(CARD_MAX_GRADE)
        );
        assert!(!model.user_grade_up_item_by_item_id.contains_key(&1800));

        grant_content(
            &store,
            &locale,
            uid,
            &mut model,
            Content {
                content_type: CONTENT_TYPE_CARD,
                content_id: card_id,
                content_amount: 1,
            },
        )
        .expect("grant overflow copy");
        assert_eq!(
            model.user_card_by_card_id.get(&card_id).map(|c| c.grade),
            Some(CARD_MAX_GRADE)
        );
        let expected_radiance = card_radiance_reward(&locale, card_id).content_amount;
        assert_eq!(
            model
                .user_grade_up_item_by_item_id
                .get(&1800)
                .map(|g| g.amount),
            Some(expected_radiance)
        );
        assert!(!model.user_grade_up_item_by_item_id.contains_key(&13001));

        // Grant 3 copies of a real accessory and confirm 3 distinct user_accessory_id rows exist.
        let acc_master_id = *locale
            .masterdata
            .accessories
            .keys()
            .next()
            .expect("real accessory in masterdata");
        let before = model.user_accessory_by_user_accessory_id.len();
        grant_content(
            &store,
            &locale,
            uid,
            &mut model,
            Content {
                content_type: CONTENT_TYPE_ACCESSORY,
                content_id: acc_master_id,
                content_amount: 3,
            },
        )
        .expect("grant 3 accessories");
        assert_eq!(
            model.user_accessory_by_user_accessory_id.len(),
            before + 3
        );
    }
}
