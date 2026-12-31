use anyhow::{Context, Result};
use chrono::{Datelike, TimeZone, Utc};
use idolfestive_core::enums::*;
use idolfestive_gamedata::{LocaleContext, MissionData};
use idolfestive_protocol::{Content, UserDailyMission, UserMission, UserModel, UserWeeklyMission};
use idolfestive_userdata::UserDataStore;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use crate::content::grant_content;

fn begin_of_next_day_utc(now_ts: i64) -> i64 {
    let dt = Utc
        .timestamp_opt(now_ts, 0)
        .single()
        .unwrap_or_else(Utc::now);
    let today_midnight = Utc
        .with_ymd_and_hms(dt.year(), dt.month(), dt.day(), 0, 0, 0)
        .single()
        .map(|d| d.timestamp())
        .unwrap_or(now_ts);
    today_midnight + 86_400
}

fn start_of_next_week_utc(now_ts: i64) -> i64 {
    let dt = Utc
        .timestamp_opt(now_ts, 0)
        .single()
        .unwrap_or_else(Utc::now);
    let days_from_monday = dt.weekday().num_days_from_monday() as i64;
    let today_midnight = Utc
        .with_ymd_and_hms(dt.year(), dt.month(), dt.day(), 0, 0, 0)
        .single()
        .map(|d| d.timestamp())
        .unwrap_or(now_ts);
    today_midnight + (7 - days_from_monday) * 86_400
}

fn has_subscription(model: &UserModel, now_ts: i64) -> bool {
    model
        .user_subscription_status_by_id
        .map
        .values()
        .flatten()
        .any(|s| s.expire_date > now_ts)
}

fn mission_pickup_allowed(mission: &MissionData, model: &UserModel, now_ts: i64) -> bool {
    match mission.pickup_type {
        Some(4) => has_subscription(model, now_ts),
        _ => true,
    }
}

fn is_mission_finished(model: &UserModel, mission_id: i32) -> bool {
    if let Some(m) = model.user_mission_by_mission_id.get(&mission_id) {
        return m.is_cleared && m.is_received_reward;
    }
    if let Some(m) = model.user_daily_mission_by_mission_id.get(&mission_id) {
        return m.is_cleared && m.is_received_reward;
    }
    if let Some(m) = model.user_weekly_mission_by_mission_id.get(&mission_id) {
        return m.is_cleared && m.is_received_reward;
    }
    false
}

fn mission_trigger_unlocked(mission: &MissionData, model: &UserModel) -> bool {
    match mission.trigger_type {
        MISSION_TRIGGER_GAME_START => true,
        MISSION_TRIGGER_CLEAR_MISSION => is_mission_finished(model, mission.trigger_condition_1),
        _ => false,
    }
}

/// Evaluates current state-derived progress for missions whose progress maps
/// directly onto persistent `UserModel` state.
fn evaluate_state_progress(locale: &LocaleContext, model: &UserModel, mission: &MissionData) -> Option<i32> {
    let p1 = mission.clear_condition_param1;
    match mission.clear_condition_type {
        MISSION_CLEAR_CONDITION_TYPE_COUNT_EVENT_MARATHON_POINT => {
            let event_id = p1?;
            let marathon_pt = model
                .user_event_marathon_by_event_master_id
                .get(&event_id)
                .and_then(|v| v.get("event_point"))
                .and_then(Value::as_i64)
                .map(|v| v as i32);
            let mining_pt = model
                .user_event_mining_by_event_master_id
                .get(&event_id)
                .and_then(|v| v.get("event_point"))
                .and_then(Value::as_i64)
                .map(|v| v as i32);
            Some(marathon_pt.or(mining_pt).unwrap_or(0))
        }
        MISSION_CLEAR_CONDITION_TYPE_USER_RANK => Some(model.user_status.rank),
        MISSION_CLEAR_CONDITION_TYPE_COUNT_LOGIN => Some(model.user_status.login_days.max(1)),
        MISSION_CLEAR_CONDITION_TYPE_COUNT_CARD => {
            Some(model.user_card_by_card_id.map.values().flatten().count() as i32)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_SPECIFIC_MEMBER => {
            let target_mid = p1?;
            let cnt = model
                .user_card_by_card_id
                .map
                .values()
                .flatten()
                .filter(|c| {
                    locale
                        .masterdata
                        .cards
                        .get(&c.card_master_id)
                        .is_some_and(|meta| meta.member_m_id == target_mid)
                })
                .count() as i32;
            Some(cnt)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_CARD_TYPE => {
            let target_role = p1?;
            let cnt = model
                .user_card_by_card_id
                .map
                .values()
                .flatten()
                .filter(|c| {
                    locale
                        .masterdata
                        .cards
                        .get(&c.card_master_id)
                        .is_some_and(|meta| meta.role == target_role)
                })
                .count() as i32;
            Some(cnt)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_LOVE_LEVEL => {
            let target_lvl = p1.unwrap_or(1);
            let cnt = model
                .user_member_by_member_id
                .map
                .values()
                .flatten()
                .filter(|m| m.love_level >= target_lvl)
                .count() as i32;
            Some(cnt)
        }
        MISSION_CLEAR_CONDITION_TYPE_CLEARED_STORY => {
            if let Some(cell_id) = p1 {
                let done = model
                    .user_story_main_by_story_main_id
                    .get(&cell_id)
                    .is_some() as i32;
                Some(done)
            } else {
                Some(
                    model
                        .user_story_main_by_story_main_id
                        .map
                        .values()
                        .flatten()
                        .count() as i32,
                )
            }
        }
        MISSION_CLEAR_CONDITION_TYPE_CLEARED_EPISODE => {
            Some(model.user_story_member_by_id.map.values().flatten().count() as i32)
        }
        MISSION_CLEAR_CONDITION_TYPE_CLEARED_STORY_SIDE => {
            Some(model.user_story_side_by_id.map.values().flatten().count() as i32)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_SUIT => {
            Some(model.user_suit_by_suit_id.map.values().flatten().count() as i32)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_VOICE => {
            Some(model.user_voice_by_voice_id.map.values().flatten().count() as i32)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_SCHOOL_IDOL_AWAKENING => {
            let cnt = model
                .user_card_by_card_id
                .map
                .values()
                .flatten()
                .filter(|c| c.is_awakening)
                .count() as i32;
            Some(cnt)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_SCHOOL_IDOL_GRADE => {
            let cnt: i32 = model
                .user_card_by_card_id
                .map
                .values()
                .flatten()
                .map(|c| c.grade)
                .sum();
            Some(cnt)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_TRAINING_TREE => {
            let cnt = model
                .user_card_by_card_id
                .map
                .values()
                .flatten()
                .filter(|c| c.is_all_training_activated)
                .count() as i32;
            Some(cnt)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_ACCESSORY => {
            Some(
                model
                    .user_accessory_by_user_accessory_id
                    .map
                    .values()
                    .flatten()
                    .count() as i32,
            )
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_READ_DAILY_THEATER => {
            Some(
                model
                    .user_daily_theater_by_daily_theater_id
                    .map
                    .values()
                    .flatten()
                    .count() as i32,
            )
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_PLAY_LIVE
        | MISSION_CLEAR_CONDITION_TYPE_COUNT_CLEARED_LIVE
            if mission.term == MISSION_TERM_FREE =>
        {
            let total: i32 = model
                .user_live_difficulty_by_difficulty_id
                .map
                .values()
                .flatten()
                .map(|d| d.clear_count)
                .sum();
            Some(total)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_CLEARED_LIVE_DIFFICULTY_TYPE
            if mission.term == MISSION_TERM_FREE =>
        {
            let diff_type = p1?;
            let total: i32 = model
                .user_live_difficulty_by_difficulty_id
                .map
                .values()
                .flatten()
                .filter(|d| {
                    locale
                        .masterdata
                        .live_difficulties
                        .get(&d.live_difficulty_id)
                        .is_some_and(|meta| meta.live_difficulty_type == diff_type)
                })
                .map(|d| d.clear_count)
                .sum();
            Some(total)
        }
        MISSION_CLEAR_CONDITION_TYPE_COUNT_FULL_COMBO if mission.term == MISSION_TERM_FREE => {
            let total = model
                .user_live_difficulty_by_difficulty_id
                .map
                .values()
                .flatten()
                .filter(|d| d.clear_count > 0 && d.max_combo > 0)
                .count() as i32;
            Some(total)
        }
        _ => None,
    }
}

fn update_meta_completion_missions(locale: &LocaleContext, model: &mut UserModel) {
    let daily_cleared = model
        .user_daily_mission_by_mission_id
        .map
        .values()
        .flatten()
        .filter(|m| {
            m.is_cleared
                && locale
                    .masterdata
                    .missions
                    .get(&m.mission_m_id)
                    .is_some_and(|md| {
                        md.clear_condition_type != MISSION_CLEAR_CONDITION_TYPE_COMPLETE_DAILY
                    })
        })
        .count() as i32;

    for m in model.user_daily_mission_by_mission_id.map.values_mut().flatten() {
        if let Some(md) = locale.masterdata.missions.get(&m.mission_m_id)
            && md.clear_condition_type == MISSION_CLEAR_CONDITION_TYPE_COMPLETE_DAILY
        {
            let target_count = m.mission_start_count.saturating_add(daily_cleared);
            if target_count > m.mission_count {
                m.mission_count = target_count;
            }
            if m.mission_count - m.mission_start_count >= md.clear_condition_count {
                m.is_cleared = true;
            }
        }
    }

    let weekly_cleared = model
        .user_weekly_mission_by_mission_id
        .map
        .values()
        .flatten()
        .filter(|m| {
            m.is_cleared
                && locale
                    .masterdata
                    .missions
                    .get(&m.mission_m_id)
                    .is_some_and(|md| {
                        md.clear_condition_type != MISSION_CLEAR_CONDITION_TYPE_COMPLETE_WEEKLY
                    })
        })
        .count() as i32;

    for m in model
        .user_weekly_mission_by_mission_id
        .map
        .values_mut()
        .flatten()
    {
        if let Some(md) = locale.masterdata.missions.get(&m.mission_m_id)
            && md.clear_condition_type == MISSION_CLEAR_CONDITION_TYPE_COMPLETE_WEEKLY
        {
            let target_count = m.mission_start_count.saturating_add(weekly_cleared);
            if target_count > m.mission_count {
                m.mission_count = target_count;
            }
            if m.mission_count - m.mission_start_count >= md.clear_condition_count {
                m.is_cleared = true;
            }
        }
    }

    let free_cleared = model
        .user_mission_by_mission_id
        .map
        .values()
        .flatten()
        .filter(|m| {
            m.is_cleared
                && locale
                    .masterdata
                    .missions
                    .get(&m.mission_m_id)
                    .is_some_and(|md| {
                        md.clear_condition_type != MISSION_CLEAR_CONDITION_TYPE_COUNT_CLEARED_MISSION
                    })
        })
        .count() as i32;

    for m in model.user_mission_by_mission_id.map.values_mut().flatten() {
        if let Some(md) = locale.masterdata.missions.get(&m.mission_m_id)
            && md.clear_condition_type == MISSION_CLEAR_CONDITION_TYPE_COUNT_CLEARED_MISSION
        {
            if free_cleared > m.mission_count {
                m.mission_count = free_cleared;
            }
            if m.mission_count >= md.clear_condition_count {
                m.is_cleared = true;
            }
        }
    }
}

fn is_active_event_mission(md: &MissionData, active_event_id: Option<i32>) -> bool {
    active_event_id.is_some()
        && md.clear_condition_type == MISSION_CLEAR_CONDITION_TYPE_COUNT_EVENT_MARATHON_POINT
        && md.clear_condition_param1 == active_event_id
}

/// Populates and refreshes active Daily, Weekly, and unlocked Free missions
/// in `model` and returns the complete `mission_master_id_list`.
pub fn sync_user_missions(locale: &LocaleContext, model: &mut UserModel) -> Vec<i32> {
    sync_user_missions_with_event(locale, model, None)
}

/// Same as [`sync_user_missions`], but also activates official `m_mission` event-point
/// goals (`MISSION_CLEAR_CONDITION_TYPE_COUNT_EVENT_MARATHON_POINT`) for `active_event_id`,
/// bypassing their historical pre-EOS `start_at`/`end_at` timestamps.
pub fn sync_user_missions_with_event(
    locale: &LocaleContext,
    model: &mut UserModel,
    active_event_id: Option<i32>,
) -> Vec<i32> {
    if model.user_status.tutorial_phase != TUTORIAL_PHASE_TUTORIAL_END {
        return Vec::new();
    }

    let now = Utc::now().timestamp();
    let next_day = begin_of_next_day_utc(now);
    let next_week = start_of_next_week_utc(now);

    // 1. Daily missions (term == 1)
    let mut active_daily_ids: Vec<i32> = Vec::new();
    if let Some(ids) = locale.masterdata.missions_by_term.get(&MISSION_TERM_DAILY) {
        for &mid in ids {
            let Some(md) = locale.masterdata.missions.get(&mid) else {
                continue;
            };
            let is_ev_mission = is_active_event_mission(md, active_event_id);
            if !is_ev_mission && (md.start_at > now || md.end_at < now) {
                continue;
            }
            if !mission_pickup_allowed(md, model, now) || !mission_trigger_unlocked(md, model) {
                continue;
            }
            active_daily_ids.push(mid);
            let mut um = model
                .user_daily_mission_by_mission_id
                .get(&mid)
                .cloned()
                .unwrap_or(UserDailyMission {
                    mission_m_id: mid,
                    is_new: true,
                    mission_start_count: 0,
                    mission_count: 0,
                    is_cleared: false,
                    is_received_reward: false,
                    cleared_expired_at: Some(next_day),
                });
            if now >= um.cleared_expired_at.unwrap_or(0) {
                um.is_new = true;
                um.mission_start_count = um.mission_count;
                um.is_cleared = false;
                um.is_received_reward = false;
                um.cleared_expired_at = Some(next_day);
            }
            if is_ev_mission
                && !um.is_cleared
                && let Some(val) = evaluate_state_progress(locale, model, md)
            {
                let next_count = um.mission_start_count.saturating_add(val);
                if next_count > um.mission_count {
                    um.mission_count = next_count;
                }
            }
            if !um.is_cleared && (um.mission_count - um.mission_start_count) >= md.clear_condition_count
            {
                um.is_cleared = true;
            }
            model.user_daily_mission_by_mission_id.insert(mid, um);
        }
    }

    // 2. Weekly missions (term == 2)
    let mut active_weekly_ids: Vec<i32> = Vec::new();
    if let Some(ids) = locale.masterdata.missions_by_term.get(&MISSION_TERM_WEEKLY) {
        for &mid in ids {
            let Some(md) = locale.masterdata.missions.get(&mid) else {
                continue;
            };
            if md.start_at > now || md.end_at < now {
                continue;
            }
            if !mission_pickup_allowed(md, model, now) || !mission_trigger_unlocked(md, model) {
                continue;
            }
            active_weekly_ids.push(mid);
            let mut um = model
                .user_weekly_mission_by_mission_id
                .get(&mid)
                .cloned()
                .unwrap_or(UserWeeklyMission {
                    mission_m_id: mid,
                    is_new: true,
                    mission_start_count: 0,
                    mission_count: 0,
                    is_cleared: false,
                    is_received_reward: false,
                    cleared_expired_at: Some(next_week),
                    new_expired_at: 0,
                });
            if now >= um.cleared_expired_at.unwrap_or(0) {
                um.is_new = true;
                um.mission_start_count = um.mission_count;
                um.is_cleared = false;
                um.is_received_reward = false;
                um.new_expired_at = 0;
                um.cleared_expired_at = Some(next_week);
            }
            if !um.is_cleared && (um.mission_count - um.mission_start_count) >= md.clear_condition_count
            {
                um.is_cleared = true;
            }
            model.user_weekly_mission_by_mission_id.insert(mid, um);
        }
    }

    // 3. Free missions (term == 3): active & unlocked (or already claimed)
    let mut active_free_ids: Vec<i32> = Vec::new();
    if let Some(ids) = locale.masterdata.missions_by_term.get(&MISSION_TERM_FREE) {
        for &mid in ids {
            let Some(md) = locale.masterdata.missions.get(&mid) else {
                continue;
            };
            let is_ev_mission = is_active_event_mission(md, active_event_id);
            if !is_ev_mission && (md.start_at > now || md.end_at < now) {
                continue;
            }
            if !mission_pickup_allowed(md, model, now) || !mission_trigger_unlocked(md, model) {
                continue;
            }
            active_free_ids.push(mid);
            let existing = model.user_mission_by_mission_id.get(&mid).cloned();
            let mut um = existing.unwrap_or_else(|| {
                let mut inherited = 0i32;
                if md.trigger_type == MISSION_TRIGGER_CLEAR_MISSION
                    && let Some(parent_md) = locale.masterdata.missions.get(&md.trigger_condition_1)
                    && parent_md.clear_condition_type == md.clear_condition_type
                    && parent_md.clear_condition_param1 == md.clear_condition_param1
                    && let Some(parent_um) =
                        model.user_mission_by_mission_id.get(&md.trigger_condition_1)
                {
                    inherited = parent_um.mission_count;
                }
                UserMission {
                    mission_m_id: mid,
                    is_new: true,
                    mission_count: inherited,
                    is_cleared: inherited >= md.clear_condition_count,
                    is_received_reward: false,
                    new_expired_at: 0,
                }
            });
            if !um.is_cleared
                && let Some(val) = evaluate_state_progress(locale, model, md)
            {
                if val > um.mission_count {
                    um.mission_count = val;
                }
                if um.mission_count >= md.clear_condition_count {
                    um.is_cleared = true;
                }
            }
            model.user_mission_by_mission_id.insert(mid, um);
        }
    }

    update_meta_completion_missions(locale, model);

    let mut all_ids =
        Vec::with_capacity(active_daily_ids.len() + active_weekly_ids.len() + active_free_ids.len());
    all_ids.extend(active_daily_ids);
    all_ids.extend(active_weekly_ids);
    all_ids.extend(active_free_ids);
    all_ids
}

/// Increments progress on active Daily, Weekly, and Free missions matching `condition_type`.
pub fn record_mission_progress(
    locale: &LocaleContext,
    model: &mut UserModel,
    condition_type: i32,
    delta: i32,
) {
    if delta <= 0 || model.user_status.tutorial_phase != TUTORIAL_PHASE_TUTORIAL_END {
        return;
    }
    let _ = sync_user_missions(locale, model);
    let Some(matching_ids) = locale.masterdata.missions_by_condition.get(&condition_type) else {
        return;
    };
    for &mid in matching_ids {
        let Some(md) = locale.masterdata.missions.get(&mid) else {
            continue;
        };
        match md.term {
            MISSION_TERM_DAILY => {
                if let Some(um) = model.user_daily_mission_by_mission_id.get_mut(&mid)
                    && !um.is_cleared
                {
                    um.mission_count = um.mission_count.saturating_add(delta);
                    if um.mission_count - um.mission_start_count >= md.clear_condition_count {
                        um.is_cleared = true;
                    }
                }
            }
            MISSION_TERM_WEEKLY => {
                if let Some(um) = model.user_weekly_mission_by_mission_id.get_mut(&mid)
                    && !um.is_cleared
                {
                    um.mission_count = um.mission_count.saturating_add(delta);
                    if um.mission_count - um.mission_start_count >= md.clear_condition_count {
                        um.is_cleared = true;
                    }
                }
            }
            MISSION_TERM_FREE => {
                if let Some(um) = model.user_mission_by_mission_id.get_mut(&mid)
                    && !um.is_cleared
                {
                    um.mission_count = um.mission_count.saturating_add(delta);
                    if um.mission_count >= md.clear_condition_count {
                        um.is_cleared = true;
                    }
                }
            }
            _ => {}
        }
    }
    update_meta_completion_missions(locale, model);
}

pub fn count_unreceived_missions(model: &UserModel) -> i32 {
    let free = model
        .user_mission_by_mission_id
        .map
        .values()
        .flatten()
        .filter(|m| m.is_cleared && !m.is_received_reward)
        .count();
    let daily = model
        .user_daily_mission_by_mission_id
        .map
        .values()
        .flatten()
        .filter(|m| m.is_cleared && !m.is_received_reward)
        .count();
    let weekly = model
        .user_weekly_mission_by_mission_id
        .map
        .values()
        .flatten()
        .filter(|m| m.is_cleared && !m.is_received_reward)
        .count();
    (free + daily + weekly) as i32
}

/// `/mission/fetchMission` -> `FetchMissionResponse`
pub fn handle_fetch_mission(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
) -> Result<Value> {
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let active_event_id =
        crate::events::current_visible_active_event(store, locale).map(|ev| ev.event_id);
    crate::events::sync_active_event_into_user_model(store, locale, user_id, &mut model);
    let mission_ids = sync_user_missions_with_event(locale, &mut model, active_event_id);
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({
        "mission_master_id_list": mission_ids,
        "user_model": model
    }))
}

/// `/mission/receiveReward` -> `MissionReceiveResponse`
pub fn handle_receive_mission_reward(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let requested_ids: Vec<i32> = req
        .get("mission_ids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_i64().map(|n| n as i32))
                .collect()
        })
        .unwrap_or_default();

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let _ = sync_user_missions(locale, &mut model);

    // Aggregate rewards by (content_type, content_id) matching Go ReceiveReward.
    let mut stacked: BTreeMap<(i32, i32), i32> = BTreeMap::new();
    for mid in requested_ids {
        let Some(md) = locale.masterdata.missions.get(&mid) else {
            continue;
        };
        let claimable = match md.term {
            MISSION_TERM_DAILY => {
                if let Some(um) = model.user_daily_mission_by_mission_id.get_mut(&mid)
                    && um.is_cleared
                    && !um.is_received_reward
                {
                    um.is_received_reward = true;
                    um.is_new = false;
                    true
                } else {
                    false
                }
            }
            MISSION_TERM_WEEKLY => {
                if let Some(um) = model.user_weekly_mission_by_mission_id.get_mut(&mid)
                    && um.is_cleared
                    && !um.is_received_reward
                {
                    um.is_received_reward = true;
                    um.is_new = false;
                    true
                } else {
                    false
                }
            }
            _ => {
                if let Some(um) = model.user_mission_by_mission_id.get_mut(&mid)
                    && um.is_cleared
                    && !um.is_received_reward
                {
                    um.is_received_reward = true;
                    um.is_new = false;
                    true
                } else {
                    false
                }
            }
        };
        if claimable {
            for r in &md.rewards {
                *stacked.entry((r.content_type, r.content_id)).or_insert(0) += r.content_amount;
            }
        }
    }

    let mut received_present_items: Vec<Content> = Vec::with_capacity(stacked.len());
    for ((content_type, content_id), content_amount) in stacked {
        let content = Content {
            content_type,
            content_id,
            content_amount,
        };
        grant_content(store, locale, user_id, &mut model, content)?;
        received_present_items.push(content);
    }

    // Re-sync so chained follow-up missions unlock immediately.
    let mission_ids = sync_user_missions(locale, &mut model);
    store.save_user_model(user_id, &model, &panels)?;

    Ok(json!({
        "mission_master_id_list": mission_ids,
        "user_model": model,
        "received_present_items": received_present_items,
        "limit_exceeded": false
    }))
}

/// `/mission/clearMissionNewBadge` -> `UserModelResponse`
/// Clears `is_new` (and sets `new_expired_at` for Weekly/Free) on all missions
/// belonging to the requested `mission_term` (1 = Daily, 2 = Weekly, 3 = Free),
/// matching Go's `user_mission.ClearMissionNewBadge`.
pub fn handle_clear_mission_new_badge(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let mission_term = req
        .get("mission_term")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let _ = sync_user_missions(locale, &mut model);

    let now = Utc::now().timestamp();
    let clear_daily = mission_term == 0 || mission_term == MISSION_TERM_DAILY;
    let clear_weekly = mission_term == 0 || mission_term == MISSION_TERM_WEEKLY;
    let clear_free = mission_term == 0 || (mission_term != MISSION_TERM_DAILY && mission_term != MISSION_TERM_WEEKLY);

    if clear_daily {
        for m in model.user_daily_mission_by_mission_id.map.values_mut().flatten() {
            if m.is_new {
                m.is_new = false;
            }
        }
    }
    if clear_weekly {
        for m in model.user_weekly_mission_by_mission_id.map.values_mut().flatten() {
            if m.is_new {
                m.is_new = false;
                m.new_expired_at = now;
            }
        }
    }
    if clear_free {
        for m in model.user_mission_by_mission_id.map.values_mut().flatten() {
            if m.is_new {
                m.is_new = false;
                m.new_expired_at = now;
            }
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extended::{
        handle_fetch_daily_theater, handle_fetch_daily_theater_archive, handle_fetch_notice,
        handle_fetch_notice_detail,
    };
    use idolfestive_core::{DataSourceMode, RegionInitMode, ResolvedPaths, RuntimeConfig};
    use idolfestive_gamedata::LocaleRegistry;
    use std::collections::HashMap;
    use std::path::PathBuf;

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
    fn missions_daily_theater_and_notices_work_end_to_end() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let cfg = RuntimeConfig::default();
        let db_path = std::env::temp_dir().join(format!(
            "test_missions_dt_notice_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).expect("open userdata");
        let (uid, _) = store
            .create_new_account(&locale, &cfg, None, "TESTPASS1234")
            .expect("create account");

        // Complete tutorial so missions activate.
        let (mut m, p) = store.load_user_model(uid).unwrap().unwrap();
        m.user_status.tutorial_phase = TUTORIAL_PHASE_TUTORIAL_END;
        store.save_user_model(uid, &m, &p).unwrap();

        // 1. Fetch missions: Daily, Weekly, and unlocked Free goals must populate.
        let fetched = handle_fetch_mission(&store, &locale, uid).unwrap();
        let ids = fetched["mission_master_id_list"].as_array().unwrap();
        assert!(
            ids.len() >= 100,
            "expected Daily + Weekly + unlocked Free missions, got {}",
            ids.len()
        );
        let daily_wire = fetched["user_model"]["user_daily_mission_by_mission_id"]
            .as_array()
            .unwrap();
        assert!(!daily_wire.is_empty(), "expected active daily missions");
        let weekly_wire = fetched["user_model"]["user_weekly_mission_by_mission_id"]
            .as_array()
            .unwrap();
        assert!(!weekly_wire.is_empty(), "expected active weekly missions");

        // 2. Record Training mission progress (condition 58 = COUNT_LESSON) and claim a cleared Daily reward.
        {
            let (mut m2, p2) = store.load_user_model(uid).unwrap().unwrap();
            record_mission_progress(&locale, &mut m2, MISSION_CLEAR_CONDITION_TYPE_COUNT_LESSON, 1);
            store.save_user_model(uid, &m2, &p2).unwrap();
        }
        let after_lesson = store.load_user_model(uid).unwrap().unwrap().0;
        let cleared_daily_id = after_lesson
            .user_daily_mission_by_mission_id
            .map
            .values()
            .flatten()
            .find(|um| um.is_cleared && !um.is_received_reward)
            .map(|um| um.mission_m_id)
            .expect("expected at least one cleared daily mission after training");

        let claimed = handle_receive_mission_reward(
            &store,
            &locale,
            uid,
            &format!(r#"{{"mission_ids":[{}]}}"#, cleared_daily_id),
        )
        .unwrap();
        assert!(
            !claimed["received_present_items"].as_array().unwrap().is_empty(),
            "claiming a cleared mission must grant its reward items"
        );
        let after_claim = store.load_user_model(uid).unwrap().unwrap().0;
        assert!(
            after_claim
                .user_daily_mission_by_mission_id
                .get(&cleared_daily_id)
                .unwrap()
                .is_received_reward
        );

        // 2b. Verify /mission/clearMissionNewBadge clears is_new for the requested term.
        let cleared_badge = handle_clear_mission_new_badge(
            &store,
            &locale,
            uid,
            r#"{"mission_term":3}"#,
        )
        .unwrap();
        assert!(cleared_badge.get("user_model").is_some());
        let after_badge = store.load_user_model(uid).unwrap().unwrap().0;
        assert!(
            after_badge
                .user_mission_by_mission_id
                .map
                .values()
                .flatten()
                .all(|m| !m.is_new),
            "clearMissionNewBadge(term=3) must clear is_new on all free missions"
        );

        // 3. Daily Theater fetch + archive must return real skits.
        let (dt_body, dt_rtype) =
            handle_fetch_daily_theater(&store, &locale, uid, "{}").unwrap();
        assert_eq!(dt_rtype, 0);
        let dt_id = dt_body["daily_theater_detail"]["daily_theater_id"]
            .as_i64()
            .unwrap();
        assert!(dt_id > 0, "expected real daily theater ID");
        assert!(
            !dt_body["daily_theater_detail"]["detail_text"]["dot_under_text"]
                .as_str()
                .unwrap()
                .is_empty()
        );
        let archive = handle_fetch_daily_theater_archive(&locale);
        assert!(archive.get("daily_theater_archive_master_rows").is_some());

        // 4. Notices fetch + detail must cover all 5 categories, include the Rules & Community
        //    branding notice (id 1000) with the Powered by idolfestive badge, and return full detail.
        let notices = handle_fetch_notice(&store).expect("fetchNotice");
        let notice_lists = notices["notice_lists"].as_array().unwrap();
        assert_eq!(notice_lists.len(), 10, "5 categories x (key, value)");
        let detail = handle_fetch_notice_detail(&store, r#"{"notice_id":1000}"#).expect("detail 1000");
        assert_eq!(detail["notice"]["notice_id"].as_i64(), Some(1000));
        let rules_body = detail["notice"]["detail_text"]["dot_under_text"]
            .as_str()
            .unwrap();
        assert!(rules_body.contains("Powered by idolfestive"));
        let detail_1001 =
            handle_fetch_notice_detail(&store, r#"{"notice_id":1001}"#).expect("detail 1001");
        assert_eq!(detail_1001["notice"]["notice_id"].as_i64(), Some(1001));
        assert!(
            detail_1001["notice"]["detail_text"]["dot_under_text"]
                .as_str()
                .unwrap()
                .contains("IdolFestive")
        );

        let _ = std::fs::remove_file(&db_path);
    }
}
