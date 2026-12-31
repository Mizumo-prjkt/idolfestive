use anyhow::{Context, Result};
use chrono::{Datelike as _, TimeZone as _, Utc};
use idolfestive_core::RuntimeConfig;
use idolfestive_core::enums::*;
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::{Content, MemberLovePanel, UserMemberGuild, UserModel};
use idolfestive_userdata::{
    BeginnerChallengeCellRecord, UserDataStore, UserMemberGuildRecord,
};
use serde_json::{Value, json};
use std::collections::HashMap;

const SHOW_CANDY_50_ID: i32 = 1300;
const SHOW_CANDY_100_ID: i32 = 1301;
const TRAINING_TICKET_ID: i32 = 2200;
const RALLY_MEGAPHONE_ID: i32 = 27002;
const DAY_SECS: i64 = 86_400;
const HALF_DAY_SECS: i64 = 43_200;

fn next_day_reset_unix(now: i64) -> i64 {
    ((now / DAY_SECS) + 1) * DAY_SECS
}

fn next_half_day_reset_unix(now: i64) -> i64 {
    ((now / HALF_DAY_SECS) + 1) * HALF_DAY_SECS
}

fn utc_day_key(now: i64) -> String {
    let dt = Utc.timestamp_opt(now, 0).single().unwrap_or_else(Utc::now);
    format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day())
}

// ============================================================================
// LP / AP Recovery & Emblem New Flags (Full Go Parity)
// ============================================================================

/// `/user/recoverLp` -> adds LP and consumes Show Candy 50, Show Candy 100, or Star Gems
pub fn handle_recover_lp(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let content_id = req
        .get("content_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let count = req
        .get("count")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .clamp(1, 999) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let lp_per_gem = locale
        .masterdata
        .constant_int
        .get(&CONSTANT_INT_SNS_COIN_FOR_LP_RECOVER)
        .copied()
        .unwrap_or(10)
        .max(1);

    match content_id {
        SHOW_CANDY_50_ID => {
            crate::content::add_user_lp(locale, &mut model, count * 50);
            if cfg.resource_config().consume_misc_items {
                let new_amt = store.add_content(
                    user_id,
                    Content {
                        content_type: CONTENT_TYPE_RECOVERY_LP,
                        content_id: SHOW_CANDY_50_ID,
                        content_amount: -count,
                    },
                )?;
                crate::content::sync_content_into_model(
                    &mut model,
                    CONTENT_TYPE_RECOVERY_LP,
                    SHOW_CANDY_50_ID,
                    new_amt,
                );
            }
        }
        SHOW_CANDY_100_ID => {
            crate::content::add_user_lp(locale, &mut model, count * 100);
            if cfg.resource_config().consume_misc_items {
                let new_amt = store.add_content(
                    user_id,
                    Content {
                        content_type: CONTENT_TYPE_RECOVERY_LP,
                        content_id: SHOW_CANDY_100_ID,
                        content_amount: -count,
                    },
                )?;
                crate::content::sync_content_into_model(
                    &mut model,
                    CONTENT_TYPE_RECOVERY_LP,
                    SHOW_CANDY_100_ID,
                    new_amt,
                );
            }
        }
        0 => {
            // Star Gems (content_id == 0)
            crate::content::add_user_lp(locale, &mut model, count * 100);
            if cfg.resource_config().consume_misc_items {
                let cost = count * lp_per_gem;
                model.user_status.free_sns_coin = (model.user_status.free_sns_coin - cost).max(0);
            }
        }
        _ => {
            // Fallback for custom recovery items
            crate::content::add_user_lp(locale, &mut model, count * 100);
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/user/recoverLpSubscription` -> daily free All Stars Pass LP recovery
pub fn handle_recover_lp_subscription(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
) -> Result<Value> {
    let now = Utc::now().timestamp();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let max_lp = locale
        .masterdata
        .user_ranks
        .get(&model.user_status.rank)
        .map(|r| r.max_lp)
        .unwrap_or(100)
        .max(1);
    crate::content::add_user_lp(locale, &mut model, max_lp);
    model.user_status.live_point_subscription_recovery_daily_count = 1;
    model.user_status.live_point_subscription_recovery_daily_reset_at = next_day_reset_unix(now);
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/user/recoverAp` -> adds AP (returning recoverable exception if over max) and consumes tickets/gems
pub fn handle_recover_ap(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let now = Utc::now().timestamp();
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let content_id = req
        .get("content_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let count = req
        .get("count")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .clamp(1, 99) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let max_ap = locale
        .masterdata
        .constant_int
        .get(&CONSTANT_INT_ACTIVITY_POINT_MAX_COUNT)
        .copied()
        .unwrap_or(3)
        .max(1);

    if model.user_status.activity_point_reset_at <= now {
        model.user_status.activity_point_count = max_ap;
        model.user_status.activity_point_reset_at = next_half_day_reset_unix(now);
    }

    let next_ap = model.user_status.activity_point_count + count;
    if next_ap > max_ap {
        return Ok((
            json!({
                "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_AP_LIMIT_EXCEEDED
            }),
            1,
        ));
    }
    model.user_status.activity_point_count = next_ap;

    if cfg.resource_config().consume_misc_items {
        match content_id {
            TRAINING_TICKET_ID => {
                let new_amt = store.add_content(
                    user_id,
                    Content {
                        content_type: CONTENT_TYPE_RECOVERY_AP,
                        content_id: TRAINING_TICKET_ID,
                        content_amount: -count,
                    },
                )?;
                crate::content::sync_content_into_model(
                    &mut model,
                    CONTENT_TYPE_RECOVERY_AP,
                    TRAINING_TICKET_ID,
                    new_amt,
                );
            }
            0 => {
                if model.user_status.activity_point_payment_recovery_daily_reset_at <= now {
                    model.user_status.activity_point_payment_recovery_daily_count = 0;
                    model.user_status.activity_point_payment_recovery_daily_reset_at =
                        next_day_reset_unix(now);
                }
                let old_count = model.user_status.activity_point_payment_recovery_daily_count;
                let new_count = old_count + count;
                model.user_status.activity_point_payment_recovery_daily_count = new_count;
                let mut total_cost = 0i32;
                for step in (old_count + 1)..=new_count {
                    let step_price = locale
                        .masterdata
                        .activity_point_recovery_prices
                        .iter()
                        .find(|(rc, _)| *rc == step)
                        .or_else(|| locale.masterdata.activity_point_recovery_prices.last())
                        .map(|(_, amt)| *amt)
                        .unwrap_or(10);
                    total_cost += step_price;
                }
                model.user_status.free_sns_coin =
                    (model.user_status.free_sns_coin - total_cost).max(0);
            }
            _ => {}
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok((json!({ "user_model": model }), 0))
}

/// `/emblem/fetchEmblem` and `/emblem/fetchEmblemById` -> mirrors `is_new` flags and clears them
pub fn handle_fetch_emblem(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let mut new_list = Vec::new();
    let mut dirty = false;
    for emblem in model.user_emblem_by_emblem_id.map.values_mut().flatten() {
        new_list.push(json!({
            "emblem_master_id": emblem.emblem_m_id,
            "is_new": emblem.is_new
        }));
        if emblem.is_new {
            emblem.is_new = false;
            dirty = true;
        }
    }
    if dirty {
        store.save_user_model(user_id, &model, &panels)?;
    }
    Ok(json!({
        "emblem_is_new_data_list": new_list,
        "user_model": model
    }))
}

// ============================================================================
// Beginner Challenge Panel (Full Go Parity)
// ============================================================================

fn evaluate_beginner_challenge_cells(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &UserModel,
    panels: &[MemberLovePanel],
) -> Result<HashMap<i32, BeginnerChallengeCellRecord>> {
    let mut state = store.list_beginner_challenge_cells(user_id)?;

    for (&cell_id, cell) in &locale.masterdata.beginner_challenge_cells {
        let existed = state.contains_key(&cell_id);
        let rec = state.entry(cell_id).or_insert(BeginnerChallengeCellRecord {
            cell_id,
            progress: 0,
            is_reward_received: false,
        });
        if rec.is_reward_received {
            continue;
        }
        let prev_progress = rec.progress;
        let computed = match cell.clear_condition_type {
            MISSION_CLEAR_CONDITION_TYPE_CLEARED_STORY_MAIN_CHAPTER => {
                let chapter_id = cell.clear_condition_count;
                let cleared = locale
                    .masterdata
                    .last_cell_for_story_chapter(chapter_id)
                    .is_some_and(|last_cell| {
                        model.user_story_main_by_story_main_id.contains_key(&last_cell)
                    });
                if cleared { chapter_id } else { 0 }
            }
            MISSION_CLEAR_CONDITION_TYPE_READ_REFERENCE_BOOK => {
                model.user_reference_book_by_id.len() as i32
            }
            MISSION_CLEAR_CONDITION_TYPE_CLEARED_EPISODE => {
                model.user_story_member_by_id.len() as i32
            }
            MISSION_CLEAR_CONDITION_TYPE_MEMBER_LOVE_PANEL_CELL => panels
                .iter()
                .map(|p| p.member_love_panel_cell_ids.as_slice().len() as i32)
                .sum(),
            MISSION_CLEAR_CONDITION_TYPE_CLEARED_STORY_SIDE => model
                .user_story_side_by_id
                .map
                .values()
                .flatten()
                .filter(|s| !s.is_new)
                .count() as i32,
            MISSION_CLEAR_CONDITION_TYPE_CLEARED_STORY => {
                model.user_story_main_by_story_main_id.len() as i32
            }
            MISSION_CLEAR_CONDITION_TYPE_CLEARED_S_RANK => model
                .user_live_difficulty_by_difficulty_id
                .map
                .values()
                .flatten()
                .filter(|d| d.max_score > 0 && d.clear_count > 0)
                .count() as i32,
            _ => {
                // Mirror progress from matching mission entries when tracked by the mission engine.
                let mut best = rec.progress;
                if let Some(mids) = locale
                    .masterdata
                    .missions_by_condition
                    .get(&cell.clear_condition_type)
                {
                    for mid in mids {
                        if let Some(um) = model.user_mission_by_mission_id.get(mid)
                            && um.mission_count > best
                        {
                            best = um.mission_count;
                        }
                    }
                }
                best
            }
        };
        if computed > rec.progress {
            rec.progress = computed;
        }
        if !existed || rec.progress != prev_progress {
            store.upsert_beginner_challenge_cell(user_id, rec)?;
        }
    }

    Ok(state)
}

pub fn build_challenge_beginner_payload(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &UserModel,
    panels: &[MemberLovePanel],
) -> Result<(Value, Vec<i32>)> {
    let cell_state = evaluate_beginner_challenge_cells(store, locale, user_id, model, panels)?;
    let mut challenge_ids: Vec<i32> = locale
        .masterdata
        .beginner_challenges
        .keys()
        .copied()
        .collect();
    challenge_ids.sort_unstable();

    let mut completed_ids = Vec::new();
    let mut active_challenge_id = 0i32;

    for &cid in &challenge_ids {
        let ch = &locale.masterdata.beginner_challenges[&cid];
        let mut cells_for_set: Vec<i32> = locale
            .masterdata
            .beginner_challenge_cells
            .values()
            .filter(|c| c.set_m_id == ch.cell_set_id)
            .map(|c| c.id)
            .collect();
        cells_for_set.sort_unstable();

        let is_completed = !cells_for_set.is_empty()
            && cells_for_set.iter().all(|cell_id| {
                cell_state
                    .get(cell_id)
                    .is_some_and(|rec| rec.is_reward_received)
            });
        if is_completed {
            completed_ids.push(cid);
        } else if active_challenge_id == 0 {
            active_challenge_id = cid;
        }
    }

    if active_challenge_id == 0 {
        active_challenge_id = challenge_ids.last().copied().unwrap_or(0);
    }

    let mut cells_json = Vec::new();
    if let Some(ch) = locale
        .masterdata
        .beginner_challenges
        .get(&active_challenge_id)
    {
        let mut cells_for_set: Vec<i32> = locale
            .masterdata
            .beginner_challenge_cells
            .values()
            .filter(|c| c.set_m_id == ch.cell_set_id)
            .map(|c| c.id)
            .collect();
        cells_for_set.sort_unstable();
        for cell_id in cells_for_set {
            let rec = cell_state.get(&cell_id).cloned().unwrap_or(
                BeginnerChallengeCellRecord {
                    cell_id,
                    progress: 0,
                    is_reward_received: false,
                },
            );
            cells_json.push(json!({
                "cell_id": rec.cell_id,
                "is_reward_received": rec.is_reward_received,
                "progress": rec.progress
            }));
        }
    }

    let payload = json!({
        "challenge_beginner": {
            "challenge_id": active_challenge_id,
            "cells": cells_json
        },
        "completed_ids": completed_ids
    });
    Ok((payload, completed_ids))
}

/// `/challenge/fetchBeginner`
pub fn handle_challenge_fetch_beginner(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
) -> Result<Value> {
    let (model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let (payload, _) =
        build_challenge_beginner_payload(store, locale, user_id, &model, &panels)?;
    Ok(payload)
}

/// `/challenge/receiveRewardBeginner`
pub fn handle_challenge_receive_reward_beginner(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let challenge_id = req
        .get("challenge_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let requested_cell_id = req
        .get("challenge_cell_id")
        .and_then(Value::as_i64)
        .map(|v| v as i32);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let mut cell_state =
        evaluate_beginner_challenge_cells(store, locale, user_id, &model, &panels)?;

    let mut received_cell_contents: Vec<Content> = Vec::new();
    let mut received_complete_contents: Vec<Content> = Vec::new();
    let cell_limit_exceeded = false;
    let complete_limit_exceeded = false;

    let mut cells_to_claim: Vec<i32> = Vec::new();
    if let Some(cid) = requested_cell_id {
        if cell_state.get(&cid).is_none_or(|r| !r.is_reward_received) {
            cells_to_claim.push(cid);
        }
    } else if let Some(ch) = locale.masterdata.beginner_challenges.get(&challenge_id) {
        let mut all_cleared = true;
        let mut set_cells: Vec<_> = locale
            .masterdata
            .beginner_challenge_cells
            .values()
            .filter(|c| c.set_m_id == ch.cell_set_id)
            .collect();
        set_cells.sort_by_key(|c| c.id);
        for cell in set_cells {
            let rec = cell_state.get(&cell.id);
            let prog = rec.map(|r| r.progress).unwrap_or(0);
            if prog < cell.clear_condition_count {
                all_cleared = false;
                continue;
            }
            if rec.is_none_or(|r| !r.is_reward_received) {
                cells_to_claim.push(cell.id);
            }
        }
        if all_cleared {
            for (_, rw) in &ch.complete_rewards {
                let c = Content {
                    content_type: rw.content_type,
                    content_id: rw.content_id,
                    content_amount: rw.content_amount,
                };
                crate::content::deliver_reward_or_present(
                    store,
                    locale,
                    user_id,
                    &mut model,
                    c.clone(),
                    "Beginner Challenge Complete Reward",
                    30,
                )?;
                received_complete_contents.push(c);
            }
        }
    }

    for cid in cells_to_claim {
        if let Some(cell) = locale.masterdata.beginner_challenge_cells.get(&cid) {
            for rw in &cell.rewards {
                let c = Content {
                    content_type: rw.content_type,
                    content_id: rw.content_id,
                    content_amount: rw.content_amount,
                };
                crate::content::deliver_reward_or_present(
                    store,
                    locale,
                    user_id,
                    &mut model,
                    c.clone(),
                    "Beginner Challenge Cell Reward",
                    30,
                )?;
                received_cell_contents.push(c);
            }
        }
        let rec = cell_state.entry(cid).or_insert(BeginnerChallengeCellRecord {
            cell_id: cid,
            progress: 0,
            is_reward_received: true,
        });
        rec.is_reward_received = true;
        store.upsert_beginner_challenge_cell(user_id, rec)?;
    }

    store.save_user_model(user_id, &model, &panels)?;
    let (fetch_val, _) =
        build_challenge_beginner_payload(store, locale, user_id, &model, &panels)?;

    Ok(json!({
        "user_model": model,
        "received_cell_contents": received_cell_contents,
        "received_complete_contents": received_complete_contents,
        "cell_limit_exceeded": cell_limit_exceeded,
        "complete_limit_exceeded": complete_limit_exceeded,
        "challenge_beginner": fetch_val["challenge_beginner"],
        "completed_ids": fetch_val["completed_ids"]
    }))
}

// ============================================================================
// School Idol Channels / Member Guild (Full Go Parity)
// ============================================================================

fn current_member_guild_cycle(locale: &LocaleContext, now: i64) -> (i32, i64, i64, bool) {
    if let Some(p) = locale.masterdata.member_guild_period.as_ref()
        && p.one_cycle_secs > 0
    {
        let elapsed = (now - p.start_at).max(0);
        let gid = ((elapsed / p.one_cycle_secs) + 1) as i32;
        let end_at = p.start_at + p.one_cycle_secs * (gid as i64);
        let start_at = end_at - p.one_cycle_secs;
        let offset = now - start_at;
        let in_ranking = offset >= p.ranking_start_secs && offset < p.ranking_end_secs;
        return (gid, start_at, end_at, in_ranking);
    }
    let gid = ((now / (7 * DAY_SECS)) + 1) as i32;
    let start_at = ((gid - 1) as i64) * 7 * DAY_SECS;
    (gid, start_at, start_at + 7 * DAY_SECS, true)
}

fn guild_term_bounds(locale: &LocaleContext, guild_id: i32) -> (i64, i64) {
    if let Some(p) = locale.masterdata.member_guild_period.as_ref()
        && p.one_cycle_secs > 0
    {
        let end_at = p.start_at + p.one_cycle_secs * (guild_id as i64);
        let start_at = end_at - p.one_cycle_secs;
        return (start_at, end_at);
    }
    let start_at = ((guild_id.max(1) - 1) as i64) * 7 * DAY_SECS;
    (start_at, start_at + 7 * DAY_SECS)
}

fn guild_term_year(locale: &LocaleContext, guild_id: i32) -> i32 {
    let (_, end_at) = guild_term_bounds(locale, guild_id);
    Utc.timestamp_opt(end_at, 0)
        .single()
        .map(|dt| dt.year())
        .unwrap_or_else(|| Utc::now().year())
}

fn guild_constants(locale: &LocaleContext) -> (i32, i32, i32) {
    if let Some(c) = locale.masterdata.member_guild_constant.as_ref() {
        (
            c.join_condition_point.max(0),
            c.join_condition_rank.max(1),
            c.support_point.max(1),
        )
    } else {
        (0, 1, 100)
    }
}

fn build_guild_one_term(
    store: &UserDataStore,
    locale: &LocaleContext,
    guild_id: i32,
    truncate_to_10: bool,
) -> Result<Value> {
    let (start_at, end_at) = guild_term_bounds(locale, guild_id);
    let (join_pts, join_rank, _) = guild_constants(locale);
    let totals = store.list_member_guild_channel_totals(guild_id, join_pts, join_rank)?;

    let mut rows: Vec<(i32, i32)> = locale
        .masterdata
        .members
        .keys()
        .map(|&mid| (mid, totals.get(&mid).copied().unwrap_or(0)))
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let limit = if truncate_to_10 {
        rows.len().min(10)
    } else {
        rows.len()
    };
    let channels: Vec<Value> = rows
        .into_iter()
        .take(limit)
        .enumerate()
        .map(|(idx, (mid, pts))| {
            json!({
                "order": (idx + 1) as i32,
                "total_point": pts,
                "member_master_id": mid
            })
        })
        .collect();

    Ok(json!({
        "member_guild_id": guild_id,
        "start_at": start_at,
        "end_at": end_at,
        "channels": channels
    }))
}

fn build_guild_animation_infos(
    store: &UserDataStore,
    locale: &LocaleContext,
    guild_id: i32,
) -> Result<Vec<Value>> {
    let (join_pts, join_rank, _) = guild_constants(locale);
    let totals = store.list_member_guild_channel_totals(guild_id, join_pts, join_rank)?;
    let mut rows: Vec<(i32, i32)> = locale
        .masterdata
        .members
        .keys()
        .map(|&mid| (mid, totals.get(&mid).copied().unwrap_or(0)))
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(rows
        .into_iter()
        .enumerate()
        .map(|(idx, (mid, pts))| {
            json!({
                "member_master_id": mid,
                "member_guild_ranking_order": (idx + 1) as i32,
                "member_guild_ranking_point": pts
            })
        })
        .collect())
}

fn build_guild_top_status_real(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &UserModel,
) -> Result<Value> {
    let now = Utc::now().timestamp();
    let (gid, _, _, _) = current_member_guild_cycle(locale, now);
    let anim = build_guild_animation_infos(store, locale, gid)?;
    let prev_anim = if gid > 1 {
        build_guild_animation_infos(store, locale, gid - 1)?
    } else {
        Vec::new()
    };

    let (order, user_point, daily_coop) = if let Some(mid) =
        model.user_status.member_guild_member_master_id
    {
        let rec = store.get_user_member_guild(user_id, gid)?;
        let pts = rec.as_ref().map(|r| r.total_point).unwrap_or(0);
        let rank = store.get_user_member_guild_rank(gid, mid, pts, 10_000)?;
        let day_key = utc_day_key(now);
        let coop = store.get_member_guild_daily_coop(gid, mid, &day_key)?;
        (rank, pts, coop)
    } else {
        (0, 0, 0)
    };

    Ok(json!({
        "member_guild_ranking_animation_info": anim,
        "member_guild_ranking_result_animation_info": prev_anim,
        "is_top_ranking_display": false,
        "member_guild_info": {
            "member_guild_user_ranking_order": order,
            "member_guild_user_ranking_point": user_point,
            "daily_coop_point": daily_coop,
            "coop_reward_period_at": next_half_day_reset_unix(now)
        }
    }))
}

/// `/memberGuild/joinMemberGuild`
pub fn handle_member_guild_join(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let now = Utc::now().timestamp();
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let member_id = req
        .get("member_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32;
    let (gid, _, _, _) = current_member_guild_cycle(locale, now);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let mut rec = store
        .get_user_member_guild(user_id, gid)?
        .unwrap_or(UserMemberGuildRecord {
            user_id,
            member_guild_id: gid,
            member_master_id: member_id,
            love_point: 0,
            voltage_point: 0,
            support_point: 0,
            total_point: 0,
            daily_support_point: 0,
            support_point_count_reset_at: 0,
            reward_claimed: false,
            updated_at: now,
        });
    rec.member_master_id = member_id;
    rec.updated_at = now;
    store.upsert_user_member_guild(&rec)?;

    model.user_status.member_guild_member_master_id = Some(member_id);
    model.user_status.member_guild_last_updated_at = now;
    model.user_member_guild_by_id.insert(
        gid,
        UserMemberGuild {
            member_guild_id: gid,
            member_master_id: member_id,
            love_point: rec.love_point,
            voltage_point: rec.voltage_point,
            support_point: rec.support_point,
            total_point: rec.total_point,
            daily_support_point: rec.daily_support_point,
            support_point_count_reset_at: rec.support_point_count_reset_at,
            ..Default::default()
        },
    );
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/memberGuild/fetchMemberGuildTop`
pub fn handle_member_guild_top(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
) -> Result<Value> {
    let (model, _) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let status = build_guild_top_status_real(store, locale, user_id, &model)?;
    Ok(json!({
        "member_guild_top_status": status,
        "user_model_diff": model
    }))
}

/// `/memberGuild/fetchMemberGuildSelect`
pub fn handle_member_guild_select(store: &UserDataStore, locale: &LocaleContext) -> Result<Value> {
    let now = Utc::now().timestamp();
    let (gid, _, _, _) = current_member_guild_cycle(locale, now);
    let prev_gid = (gid - 1).max(1);
    let prev_term = build_guild_one_term(store, locale, prev_gid, false)?;
    Ok(json!({
        "previous_member_guild_ranking": prev_term
    }))
}

fn build_guild_ranking_year(
    store: &UserDataStore,
    locale: &LocaleContext,
    requested_year: i32,
) -> Result<Value> {
    let now = Utc::now().timestamp();
    let (current_gid, _, _, in_ranking) = current_member_guild_cycle(locale, now);
    let last_id = if in_ranking {
        current_gid
    } else {
        (current_gid - 1).max(1)
    };
    let view_year = if requested_year > 0 {
        requested_year
    } else {
        guild_term_year(locale, last_id)
    };

    let mut list = Vec::new();
    let mut prev_year: Option<i32> = None;
    let mut next_year: Option<i32> = None;

    // Limit scan window to recent cycles so performance stays sub-millisecond even decades past epoch.
    let start_scan = (last_id - 120).max(1);
    for id in start_scan..=last_id {
        let yr = guild_term_year(locale, id);
        if yr < view_year {
            prev_year = Some(yr);
        } else if yr == view_year {
            list.push(build_guild_one_term(store, locale, id, id != last_id)?);
        } else {
            next_year = Some(yr);
            break;
        }
    }

    Ok(json!({
        "view_year": view_year,
        "next_year": next_year,
        "previous_year": prev_year,
        "member_guild_ranking_list": list
    }))
}

/// `/memberGuild/fetchMemberGuildRanking`
pub fn handle_member_guild_ranking(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
) -> Result<Value> {
    let now = Utc::now().timestamp();
    let (gid, _, _, _) = current_member_guild_cycle(locale, now);
    let ranking = build_guild_ranking_year(store, locale, 0)?;

    let mut user_ranking_list = Vec::new();
    if let Some((model, _)) = store.load_user_model(user_id)?
        && let Some(mid) = model.user_status.member_guild_member_master_id
    {
        let top_users = store.list_member_guild_user_rankings(gid, mid, 100)?;
        let mut top_cells = Vec::new();
        let mut prev_pts = -1i32;
        let mut order = 0i32;
        for (idx, (uid, pts)) in top_users.iter().enumerate() {
            if *pts != prev_pts {
                order = (idx + 1) as i32;
                prev_pts = *pts;
            }
            if let Some((um, _)) = store.load_user_model(*uid)? {
                let st = &um.user_status;
                let fav = um.user_card_by_card_id.get(&st.recommend_card_master_id);
                top_cells.push(json!({
                    "order": order,
                    "point": *pts,
                    "user_data": {
                        "user_id": *uid,
                        "user_name": st.name,
                        "user_rank": st.rank,
                        "card_master_id": st.recommend_card_master_id,
                        "level": fav.map(|c| c.level).unwrap_or(1),
                        "is_awakening": fav.map(|c| c.is_awakening_image).unwrap_or(false),
                        "is_all_training_activated": fav.map(|c| c.is_all_training_activated).unwrap_or(false),
                        "emblem_master_id": st.emblem_id
                    }
                }));
            }
        }
        let my_cells: Vec<Value> = top_cells
            .iter()
            .filter(|c| c["user_data"]["user_id"].as_i64() == Some(user_id as i64))
            .cloned()
            .collect();
        user_ranking_list.push(json!({
            "member_guild_id": gid,
            "top_ranking": top_cells,
            "my_ranking": my_cells,
            "ranking_borders": []
        }));
    }

    Ok(json!({
        "member_guild_ranking": ranking,
        "member_guild_user_ranking_list": user_ranking_list
    }))
}

/// `/memberGuild/fetchMemberGuildRankingYear`
pub fn handle_member_guild_ranking_year(
    store: &UserDataStore,
    locale: &LocaleContext,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let year = req
        .get("year")
        .and_then(Value::as_i64)
        .map(|y| y as i32)
        .unwrap_or(0);
    Ok(json!({
        "member_guild_ranking": build_guild_ranking_year(store, locale, year)?
    }))
}

/// `/memberGuild/cheerMemberGuild` -> free daily cheer or Rally Megaphone cheer + Present rewards
pub fn handle_member_guild_cheer(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let now = Utc::now().timestamp();
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let item_amount = req
        .get("cheer_item_amount")
        .and_then(Value::as_i64)
        .map(|v| v.clamp(1, 500) as i32);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let (gid, _, _, in_ranking) = current_member_guild_cycle(locale, now);
    let member_id = model
        .user_status
        .member_guild_member_master_id
        .unwrap_or(1);
    let (_, _, support_pt_unit) = guild_constants(locale);

    let mut rec = store
        .get_user_member_guild(user_id, gid)?
        .unwrap_or(UserMemberGuildRecord {
            user_id,
            member_guild_id: gid,
            member_master_id: member_id,
            love_point: 0,
            voltage_point: 0,
            support_point: 0,
            total_point: 0,
            daily_support_point: 0,
            support_point_count_reset_at: 0,
            reward_claimed: false,
            updated_at: now,
        });

    let count = match item_amount {
        None => {
            rec.support_point_count_reset_at = next_half_day_reset_unix(now);
            1
        }
        Some(n) => {
            if cfg.resource_config().consume_member_cheer_item {
                let new_amt = store.add_content(
                    user_id,
                    Content {
                        content_type: CONTENT_TYPE_MEMBER_GUILD_SUPPORT,
                        content_id: RALLY_MEGAPHONE_ID,
                        content_amount: -n,
                    },
                )?;
                crate::content::sync_content_into_model(
                    &mut model,
                    CONTENT_TYPE_MEMBER_GUILD_SUPPORT,
                    RALLY_MEGAPHONE_ID,
                    new_amt,
                );
            }
            n
        }
    };

    if in_ranking {
        let gain = support_pt_unit.saturating_mul(count);
        rec.support_point = rec.support_point.saturating_add(gain);
        rec.daily_support_point = rec.daily_support_point.saturating_add(gain);
        rec.total_point = rec
            .love_point
            .saturating_add(rec.voltage_point)
            .saturating_add(rec.support_point);
        let day_key = utc_day_key(now);
        store.add_member_guild_daily_coop(gid, member_id, &day_key, gain)?;
    }
    rec.updated_at = now;
    store.upsert_user_member_guild(&rec)?;

    model.user_member_guild_by_id.insert(
        gid,
        UserMemberGuild {
            member_guild_id: gid,
            member_master_id: member_id,
            love_point: rec.love_point,
            voltage_point: rec.voltage_point,
            support_point: rec.support_point,
            total_point: rec.total_point,
            daily_support_point: rec.daily_support_point,
            support_point_count_reset_at: rec.support_point_count_reset_at,
            ..Default::default()
        },
    );

    let mut rewards = Vec::new();
    let pool = locale
        .masterdata
        .member_guild_cheer_rewards
        .get(&member_id)
        .filter(|v| !v.is_empty());
    for i in 0..count {
        let content = if let Some(list) = pool {
            let pick = ((now as usize).wrapping_add(i as usize * 7) + (user_id as usize)) % list.len();
            let row = &list[pick];
            Content {
                content_type: row.content_type,
                content_id: row.content_id,
                content_amount: row.content_amount,
            }
        } else {
            Content {
                content_type: CONTENT_TYPE_GAME_MONEY,
                content_id: 1200,
                content_amount: 5000,
            }
        };
        store.add_present(
            user_id,
            content.clone(),
            "School Idol Channel Cheer Reward",
            30,
        )?;
        rewards.push(content);
    }

    store.save_user_model(user_id, &model, &panels)?;
    let status = build_guild_top_status_real(store, locale, user_id, &model)?;
    Ok(json!({
        "rewards": rewards,
        "member_guild_top_status": status,
        "user_model_diff": model
    }))
}
