use anyhow::{Context, Result};
use chrono::{Datelike, Utc};
use idolfestive_core::enums::*;
use idolfestive_core::{KlabDict, RuntimeConfig};
use idolfestive_gamedata::{LiveDifficultyData, LiveDifficultyMission, LocaleContext};
use idolfestive_protocol::*;
use idolfestive_userdata::UserDataStore;
use rand::Rng;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tracing::info;

use crate::content::{
    add_member_love_point, add_user_exp, add_user_lp, card_radiance_reward,
    center_bond_gain_based_on_bond_gain, deliver_reward_or_present, grant_content,
    increase_member_love_level_limit, love_level_from_love_point, next_trigger_id,
    repair_member_love_point_limits, sync_content_into_model, sync_member_bond_unlocks,
};

fn unlock_post_tutorial_systems(model: &mut UserModel) {
    for scene in [
        UNLOCK_SCENE_TYPE_LESSON,
        UNLOCK_SCENE_TYPE_FREE_LIVE,
        UNLOCK_SCENE_TYPE_ACCESSORY,
        UNLOCK_SCENE_TYPE_STORY_MEMBER,
        UNLOCK_SCENE_TYPE_EVENT,
        UNLOCK_SCENE_TYPE_REFERENCE_BOOK_SELECT,
    ] {
        model.user_unlock_scenes_by_enum.insert(
            scene,
            UserUnlockScene {
                unlock_scene_type: scene,
                status: UNLOCK_SCENE_STATUS_OPEN,
            },
        );
    }
    for book_id in [1001, 1002, 1003, 1004] {
        model.user_reference_book_by_id.insert(
            book_id,
            UserReferenceBook {
                reference_book_id: book_id,
            },
        );
    }
}

pub fn handle_tutorial_core_playable_end(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if model.user_status.tutorial_phase == TUTORIAL_PHASE_CORE_PLAYABLE {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_TIMING_ADJUSTER;
        store.save_user_model(user_id, &model, &panels)?;
    }
    Ok(json!({ "user_model": model }))
}

pub fn handle_tutorial_timing_adjuster_end(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if model.user_status.tutorial_phase == TUTORIAL_PHASE_TIMING_ADJUSTER {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_FAVORIATE_MEMBER;
        store.save_user_model(user_id, &model, &panels)?;
    }
    Ok(json!({ "user_model": model }))
}

pub fn handle_tutorial_phase_end(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let next = match model.user_status.tutorial_phase {
        TUTORIAL_PHASE_NAME_INPUT => TUTORIAL_PHASE_CORE_PLAYABLE,
        TUTORIAL_PHASE_CORE_PLAYABLE => TUTORIAL_PHASE_TIMING_ADJUSTER,
        TUTORIAL_PHASE_TIMING_ADJUSTER => TUTORIAL_PHASE_FAVORIATE_MEMBER,
        TUTORIAL_PHASE_STORY1 => TUTORIAL_PHASE_STORY2,
        TUTORIAL_PHASE_STORY2 => TUTORIAL_PHASE_STORY3,
        TUTORIAL_PHASE_STORY3 => TUTORIAL_PHASE_STORY4,
        TUTORIAL_PHASE_STORY4 => TUTORIAL_PHASE_FAVORIATE_MEMBER,
        TUTORIAL_PHASE_FAVORIATE_MEMBER => TUTORIAL_PHASE_LOVE_POINT_UP,
        TUTORIAL_PHASE_LOVE_POINT_UP => TUTORIAL_PHASE_TRAINING_LEVEL_UP,
        TUTORIAL_PHASE_TRAINING_LEVEL_UP => TUTORIAL_PHASE_TRAINING_ACTIVATE_CELL,
        TUTORIAL_PHASE_TRAINING_ACTIVATE_CELL => TUTORIAL_PHASE_DECK_EDIT,
        TUTORIAL_PHASE_DECK_EDIT => TUTORIAL_PHASE_SUIT_CHANGE,
        TUTORIAL_PHASE_SUIT_CHANGE => TUTORIAL_PHASE_GACHA,
        TUTORIAL_PHASE_STORY5 => TUTORIAL_PHASE_GACHA,
        TUTORIAL_PHASE_GACHA => TUTORIAL_PHASE_FINAL,
        _ => TUTORIAL_PHASE_TUTORIAL_END,
    };
    model.user_status.tutorial_phase = next;
    if next == TUTORIAL_PHASE_TUTORIAL_END {
        model.user_status.tutorial_end_at = Utc::now().timestamp();
        unlock_post_tutorial_systems(&mut model);
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_tutorial_skip(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    model.user_status.tutorial_phase = TUTORIAL_PHASE_TUTORIAL_END;
    model.user_status.tutorial_end_at = Utc::now().timestamp();
    unlock_post_tutorial_systems(&mut model);
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_gacha_menu(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
) -> Result<Value> {
    let (model, _) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let mut list: Vec<Value> = crate::events::active_dynamic_gachas(store, locale)
        .into_iter()
        .map(|g| g.client_gacha)
        .collect();
    if let Some(pass_banner) = crate::events::build_subscription_pass_gacha(locale, &model) {
        list.push(pass_banner.client_gacha);
    }
    for g in &locale.serverdata.gacha_list {
        if g.gacha_master_id == 999_999
            && model.user_status.tutorial_phase != TUTORIAL_PHASE_GACHA
        {
            continue;
        }
        list.push(g.client_gacha.clone());
    }
    Ok(json!({
        "gacha_list": list,
        "gacha_unconfirmed": null,
        "user_model_diff": model
    }))
}

fn roll_dynamic_gacha_card(
    locale: &LocaleContext,
    banner: &crate::events::DynamicGachaBanner,
    slot_idx: usize,
    draw_count: usize,
    draw_variant: i32,
    rng: &mut impl Rng,
) -> (i32, i32) {
    let ur_rate = banner.ur_rate_pct.clamp(1, 100);
    let sr_cutoff = (ur_rate + 10).min(100);
    let is_last_slot = draw_count >= 10 && slot_idx + 1 == draw_count;
    let (target_rarity, lot_type) = if is_last_slot && draw_variant == 3 {
        (30, GACHA_LOT_TYPE_ASSURANCE)
    } else if is_last_slot && draw_variant == 2 {
        let roll = rng.gen_range(0..100);
        (if roll < ur_rate { 30 } else { 20 }, GACHA_LOT_TYPE_ASSURANCE)
    } else {
        let roll = rng.gen_range(0..100);
        if roll < ur_rate {
            (30, GACHA_LOT_TYPE_NORMAL)
        } else if roll < sr_cutoff {
            (20, GACHA_LOT_TYPE_NORMAL)
        } else {
            (10, GACHA_LOT_TYPE_NORMAL)
        }
    };

    if target_rarity == 30 && !banner.featured_ur_ids.is_empty() {
        let rate_up_pct = if is_last_slot && draw_variant == 3 { 60 } else { 50 };
        if rng.gen_range(0..100) < rate_up_pct {
            let cid = banner.featured_ur_ids[rng.gen_range(0..banner.featured_ur_ids.len())];
            return (cid, lot_type);
        }
    }
    if target_rarity == 20 && !banner.featured_sr_ids.is_empty() && rng.gen_range(0..100) < 50 {
        let cid = banner.featured_sr_ids[rng.gen_range(0..banner.featured_sr_ids.len())];
        return (cid, lot_type);
    }

    let pool: Vec<i32> = locale
        .masterdata
        .cards
        .values()
        .filter(|c| c.card_rarity_type == target_rarity)
        .map(|c| c.id)
        .collect();
    let cid = if !pool.is_empty() {
        pool[rng.gen_range(0..pool.len())]
    } else {
        *locale.masterdata.cards.keys().next().unwrap_or(&100011001)
    };
    (cid, lot_type)
}

pub fn handle_gacha_draw(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let draw_id = req
        .get("gacha_draw_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let gacha_id = req
        .get("gacha_master_id")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or_else(|| draw_id / 10);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if model.user_status.tutorial_phase == TUTORIAL_PHASE_GACHA {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_FINAL;
    }

    let dynamic_banner = crate::events::active_dynamic_gachas(store, locale)
        .into_iter()
        .find(|b| b.gacha_master_id == gacha_id || b.gacha_master_id == draw_id / 10)
        .or_else(|| {
            crate::events::build_subscription_pass_gacha(locale, &model).filter(|b| {
                b.gacha_master_id == gacha_id || b.gacha_master_id == draw_id / 10
            })
        });

    let static_entry = if dynamic_banner.is_none() {
        Some(
            locale
                .serverdata
                .gachas
                .get(&gacha_id)
                .or_else(|| locale.serverdata.gacha_list.first())
                .context("no gacha banners configured in serverdata")?,
        )
    } else {
        None
    };

    let client_gacha_val = match (&dynamic_banner, static_entry) {
        (Some(dyn_b), _) => dyn_b.client_gacha.clone(),
        (None, Some(st)) => st.client_gacha.clone(),
        _ => unreachable!(),
    };

    let matched_draw = client_gacha_val
        .get("gacha_draws")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|d| d.get("gacha_draw_master_id").and_then(Value::as_i64) == Some(draw_id as i64))
                .or_else(|| arr.first())
        });
    let draw_count = matched_draw
        .and_then(|d| d.get("draw_count").and_then(Value::as_i64))
        .unwrap_or(1) as usize;
    let payment_type = matched_draw
        .and_then(|d| d.get("gacha_payment_type").and_then(Value::as_i64))
        .unwrap_or(GACHA_PAYMENT_TYPE_SNS_COIN as i64) as i32;
    let payment_master_id = matched_draw
        .and_then(|d| d.get("gacha_payment_master_id").and_then(Value::as_i64))
        .unwrap_or(0) as i32;
    let payment_amount = matched_draw
        .and_then(|d| d.get("gacha_payment_amount").and_then(Value::as_i64))
        .unwrap_or(0) as i32;

    if payment_amount > 0 {
        if payment_type == GACHA_PAYMENT_TYPE_GACHA_TICKET && payment_master_id > 0 {
            if cfg.resource_config().consume_misc_items
                || cfg.subscription_mode == idolfestive_core::SubscriptionMode::InGameExchange
            {
                let next_amt = store.add_content(
                    user_id,
                    Content {
                        content_type: CONTENT_TYPE_GACHA_TICKET,
                        content_id: payment_master_id,
                        content_amount: -payment_amount,
                    },
                )?;
                crate::content::sync_content_into_model(
                    &mut model,
                    CONTENT_TYPE_GACHA_TICKET,
                    payment_master_id,
                    next_amt,
                );
            }
        } else if cfg.resource_config().consume_gacha_currency {
            model.user_status.free_sns_coin =
                (model.user_status.free_sns_coin - payment_amount).max(0);
        }
    }

    let mut rng = rand::thread_rng();
    let weighted_groups: Vec<(&idolfestive_gamedata::GachaGroupData, i64)> = static_entry
        .map(|entry| {
            entry
                .gacha_groups
                .iter()
                .filter_map(|gid| {
                    let g = locale.serverdata.gacha_groups.get(gid)?;
                    if g.card_ids.is_empty() {
                        None
                    } else {
                        Some((g, g.group_weight.max(1)))
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let total_weight: i64 = weighted_groups.iter().map(|(_, w)| *w).sum();
    let draw_variant = draw_id % 10;

    let mut result_cards = Vec::with_capacity(draw_count);
    for slot_idx in 0..draw_count {
        let (card_id, lot_type) = if let Some(ref dyn_b) = dynamic_banner {
            roll_dynamic_gacha_card(locale, dyn_b, slot_idx, draw_count, draw_variant, &mut rng)
        } else if total_weight > 0 {
            let mut roll = rng.gen_range(0..total_weight);
            let mut chosen = weighted_groups[0].0;
            for (g, w) in &weighted_groups {
                if roll < *w {
                    chosen = g;
                    break;
                }
                roll -= *w;
            }
            (
                chosen.card_ids[rng.gen_range(0..chosen.card_ids.len())],
                GACHA_LOT_TYPE_NORMAL,
            )
        } else {
            (
                *locale.masterdata.cards.keys().next().unwrap_or(&100011001),
                GACHA_LOT_TYPE_NORMAL,
            )
        };

        let existing = model.user_card_by_card_id.get(&card_id).cloned();
        let is_max_duplicate = existing.as_ref().is_some_and(|c| c.grade >= CARD_MAX_GRADE);
        // Match Go AddUserCardByCardMasterId: brand new cards report before_grade=0, after_grade=0;
        // max-grade duplicates report before_grade=5, after_grade=5 with non-null School Idol Radiance
        // in `content` (Unity's CardDM.GetCardGradeUpThumbnailVOs throws NullReferenceException if null).
        let before_grade = existing.as_ref().map(|c| c.grade).unwrap_or(0);
        grant_content(
            store,
            locale,
            user_id,
            &mut model,
            Content {
                content_type: CONTENT_TYPE_CARD,
                content_id: card_id,
                content_amount: 1,
            },
        )?;
        let after = model.user_card_by_card_id.get(&card_id);
        let after_grade = if is_max_duplicate {
            CARD_MAX_GRADE
        } else {
            after.map(|c| c.grade).unwrap_or(0)
        };
        let level = after.map(|c| c.level).unwrap_or(1);
        let converted_content = if is_max_duplicate {
            Some(card_radiance_reward(locale, card_id))
        } else {
            None
        };
        let (before_love_level_limit, after_love_level_limit) = if let Some(card_meta) =
            locale.masterdata.cards.get(&card_id)
        {
            if is_max_duplicate {
                let lvl = model
                    .user_member_by_member_id
                    .get(&card_meta.member_m_id)
                    .map(|m| love_level_from_love_point(locale, m.love_point_limit))
                    .unwrap_or(1);
                (lvl, lvl)
            } else {
                let plus_level = locale
                    .masterdata
                    .card_rarities
                    .get(&card_meta.card_rarity_type)
                    .map(|r| r.plus_level)
                    .unwrap_or(1);
                increase_member_love_level_limit(
                    locale,
                    &mut model,
                    card_meta.member_m_id,
                    plus_level,
                )
            }
        } else {
            (1, 1)
        };
        result_cards.push(json!({
            "gacha_lot_type": lot_type,
            "card_master_id": card_id,
            "level": level,
            "before_grade": before_grade,
            "after_grade": after_grade,
            "content": converted_content,
            "limit_exceeded": false,
            "before_love_level_limit": before_love_level_limit,
            "after_love_level_limit": after_love_level_limit
        }));
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({
        "gacha": client_gacha_val,
        "result_cards": result_cards,
        "result_bonuses": null,
        "retry_gacha": null,
        "stepup_next_step": null,
        "user_model_diff": model
    }))
}

pub fn handle_live_music_select(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
) -> Result<Value> {
    let (model, _) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let now_utc = Utc::now();
    let (weekday, next_weekday_at) = crate::login_bonus::compute_weekday_state(cfg, now_utc);
    let day_key = crate::login_bonus::server_day_key(cfg, now_utc);
    let enforce_daily = cfg.resource_config().consume_daily_live_limit;
    let daily_plays = store
        .list_live_daily_plays_for_day(user_id, &day_key)
        .unwrap_or_default();
    let live_dailies: Vec<Value> = locale
        .masterdata
        .live_dailies
        .values()
        .filter(|d| d.weekday == weekday)
        .map(|d| {
            let play_rec = daily_plays.get(&d.id);
            let used = if enforce_daily {
                play_rec.map(|p| p.play_count).unwrap_or(0)
            } else {
                0
            };
            let recovered = if enforce_daily {
                play_rec.map(|p| p.recovery_count).unwrap_or(0)
            } else {
                0
            };
            json!({
                "live_daily_master_id": d.id,
                "live_master_id": d.live_id,
                "end_at": next_weekday_at,
                "remaining_play_count": (d.limit_count - used).max(0),
                "remaining_recovery_count": (d.max_limit_count_recover - recovered).max(0)
            })
        })
        .collect();
    Ok(json!({
        "weekday_state": {
            "weekday": weekday,
            "next_weekday_at": next_weekday_at
        },
        "live_daily_list": live_dailies,
        "live_campaign_list": [],
        "live_daily_campaign_list": [],
        "live_campaign_lp_list": [],
        "live_campaign_change_drop_list": [],
        "live_campaign_notice": null,
        "live_event_common_info": crate::events::build_live_event_common_info(store, locale),
        "banner_info": {
            "banners": []
        },
        "pickup_info": crate::events::build_pickup_info_json(store, locale),
        "steady_ranking_info": null,
        "user_model_diff": model
    }))
}

fn load_live_stage_json(
    stages_dir: Option<&Path>,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    diff_id: i32,
    is_auto_play: bool,
    is_tower: bool,
) -> Value {
    let mut stage = stages_dir
        .map(|dir| dir.join(format!("{}.json", diff_id)))
        .and_then(|p| std::fs::read_to_string(&p).ok())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .unwrap_or_else(|| {
            json!({
                "live_difficulty_id": diff_id,
                "live_notes": [],
                "live_wave_settings": [],
                "note_gimmicks": [],
                "stage_gimmick_dict": []
            })
        });

    if let Some(notes) = stage.get_mut("live_notes").and_then(Value::as_array_mut) {
        if !is_tower && !notes.is_empty() {
            let drop_count = locale
                .masterdata
                .live_difficulties
                .get(&diff_id)
                .map(|d| d.drop_choose_count.max(0))
                .unwrap_or(0);
            let mut rng = rand::thread_rng();
            for _ in 0..drop_count {
                let idx = rng.gen_range(0..notes.len());
                let note_type = notes[idx]
                    .get("note_type")
                    .and_then(Value::as_i64)
                    .unwrap_or(99) as i32;
                let gimmick_id = notes[idx]
                    .get("gimmick_id")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if note_type <= NOTE_TYPE_LONG_END && gimmick_id == 0 {
                    let color = rng.gen_range(1..=NOTE_DROP_COLOR_BRONZE);
                    notes[idx]["note_random_drop_color"] = json!(color);
                }
            }
        }
        if is_auto_play {
            for note in notes.iter_mut() {
                note["auto_judge_type"] = json!(cfg.auto_judge_type);
            }
        }
    }

    stage
}

fn build_live_object(
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    stages_dir: Option<&Path>,
    req: &Value,
) -> Value {
    let diff_id = req
        .get("live_difficulty_id")
        .and_then(Value::as_i64)
        .unwrap_or(10001101) as i32;
    let deck_id = req.get("deck_id").and_then(Value::as_i64).unwrap_or(1) as i32;
    let is_auto_play = req
        .get("is_auto_play")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cell_id = req.get("cell_id").and_then(Value::as_i64).map(|v| v as i32);
    let tower_status = req.get("live_tower_status").filter(|v| v.is_object());

    let live_id = Utc::now()
        .timestamp_nanos_opt()
        .unwrap_or_else(|| Utc::now().timestamp_millis() * 1_000_000);
    let live_stage = load_live_stage_json(
        stages_dir,
        locale,
        cfg,
        diff_id,
        is_auto_play,
        tower_status.is_some(),
    );

    // Match Go client.Live.MarshalJSON: omit `tower_live` unless this is a tower live.
    let mut live_obj = serde_json::Map::new();
    live_obj.insert("live_id".into(), json!(live_id));
    live_obj.insert(
        "live_type".into(),
        json!(if tower_status.is_some() {
            LIVE_TYPE_TOWER
        } else {
            LIVE_TYPE_MANUAL
        }),
    );
    live_obj.insert("deck_id".into(), json!(deck_id));
    live_obj.insert("live_stage".into(), live_stage);
    live_obj.insert("live_partner_card".into(), Value::Null);
    live_obj.insert("is_partner_friend".into(), json!(true));
    live_obj.insert("cell_id".into(), json!(cell_id));

    if let Some(ts) = tower_status {
        let tower_id = ts.get("tower_id").and_then(Value::as_i64).unwrap_or(0) as i32;
        let floor_no = ts.get("floor_no").and_then(Value::as_i64).unwrap_or(0) as i32;
        let target_voltage = locale
            .masterdata
            .live_difficulties
            .get(&diff_id)
            .map(|d| d.target_voltage)
            .unwrap_or(100_000);
        live_obj.insert(
            "tower_live".into(),
            json!({
                "tower_id": tower_id,
                "floor_no": floor_no,
                "target_voltage": target_voltage,
                "start_voltage": 0
            }),
        );
    }

    Value::Object(live_obj)
}

pub fn handle_live_start(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    stages_dir: Option<&Path>,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let diff_id = req
        .get("live_difficulty_id")
        .and_then(Value::as_i64)
        .unwrap_or(10001101) as i32;
    let deck_id = req.get("deck_id").and_then(Value::as_i64).unwrap_or(1) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    model.user_status.latest_live_deck_id = deck_id;
    model.user_status.last_live_difficulty_id = diff_id;

    if !model
        .user_live_difficulty_by_difficulty_id
        .contains_key(&diff_id)
    {
        model.user_live_difficulty_by_difficulty_id.insert(
            diff_id,
            UserLiveDifficulty {
                live_difficulty_id: diff_id,
                ..Default::default()
            },
        );
    }

    let live_val = build_live_object(locale, cfg, stages_dir, &req);
    store.set_kv(user_id, "live", "active_start_request", &req)?;
    store.set_kv(user_id, "live", "active_live", &live_val)?;
    store.save_user_model(user_id, &model, &panels)?;

    Ok(json!({
        "live": live_val,
        "user_model_diff": model
    }))
}

pub fn handle_live_resume(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    stages_dir: Option<&Path>,
    user_id: i32,
) -> Result<Value> {
    let req = store
        .get_kv(user_id, "live", "active_start_request")?
        .context("no active live session to resume")?;

    let live_val = match store.get_kv(user_id, "live", "active_live")? {
        Some(saved) if saved.is_object() => saved,
        _ => {
            // Backward compatibility for sessions started before `active_live` was persisted:
            // rebuild the exact Live payload from `active_start_request` and persist it.
            let rebuilt = build_live_object(locale, cfg, stages_dir, &req);
            store.set_kv(user_id, "live", "active_live", &rebuilt)?;
            rebuilt
        }
    };

    let partner_user_id = req
        .get("partner_user_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let is_auto_play = req
        .get("is_auto_play")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Ok(json!({
        "live": live_val,
        "partner_user_id": partner_user_id,
        "is_auto_play": is_auto_play,
        "pickup_info": crate::events::build_pickup_info_json(store, locale),
        "weekday_state": crate::login_bonus::weekday_state_json_for(cfg, Utc::now())
    }))
}

fn parse_klab_dict_pairs(val: Option<&Value>) -> Vec<(i32, &Value)> {
    let mut out = Vec::new();
    let Some(arr) = val.and_then(Value::as_array) else {
        return out;
    };
    let mut idx = 0usize;
    while idx + 1 < arr.len() {
        if let Some(k) = arr[idx].as_i64() {
            out.push((k as i32, &arr[idx + 1]));
        }
        idx += 2;
    }
    out
}

fn deck_card_slots_opt(deck: &UserLiveDeck) -> [Option<i32>; 9] {
    [
        deck.card_master_id_1,
        deck.card_master_id_2,
        deck.card_master_id_3,
        deck.card_master_id_4,
        deck.card_master_id_5,
        deck.card_master_id_6,
        deck.card_master_id_7,
        deck.card_master_id_8,
        deck.card_master_id_9,
    ]
}

fn deck_suit_slots_opt(deck: &UserLiveDeck) -> [Option<i32>; 9] {
    [
        deck.suit_master_id_1,
        deck.suit_master_id_2,
        deck.suit_master_id_3,
        deck.suit_master_id_4,
        deck.suit_master_id_5,
        deck.suit_master_id_6,
        deck.suit_master_id_7,
        deck.suit_master_id_8,
        deck.suit_master_id_9,
    ]
}

fn live_center_slot_indices(locale: &LocaleContext, live_id: i32) -> HashSet<i32> {
    let mut centers = HashSet::new();
    if let Some(live) = locale.masterdata.lives.get(&live_id)
        && let Some(entries) = locale
            .masterdata
            .live_member_mappings
            .get(&live.live_member_mapping_id)
    {
        for e in entries {
            if e.is_center && (1..=9).contains(&e.position) {
                centers.insert(e.position - 1);
            }
        }
    }
    centers
}

fn resolve_live_drop_groups(
    locale: &LocaleContext,
    ld: &LiveDifficultyData,
) -> (Option<i32>, Option<i32>) {
    if ld.unlock_pattern == LIVE_UNLOCK_PATTERN_DAILY {
        let weekday = Utc::now().weekday().number_from_monday() as i32;
        if let Some(daily) = locale
            .masterdata
            .live_dailies
            .values()
            .find(|d| d.live_id == ld.live_id && d.weekday == weekday)
            .or_else(|| {
                locale
                    .masterdata
                    .live_dailies
                    .values()
                    .find(|d| d.live_id == ld.live_id)
            })
            && let Some(&(drop_gid, rare_gid)) = locale
                .masterdata
                .live_daily_difficulties
                .get(&(daily.id, ld.live_difficulty_id))
        {
            return (Some(drop_gid), Some(rare_gid));
        }
    }
    (ld.drop_content_group_id, ld.rare_drop_content_group_id)
}

#[allow(clippy::too_many_arguments)]
fn roll_live_drops(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
    normal_gid: Option<i32>,
    rare_gid: Option<i32>,
    drop_color: i32,
    drop_count: usize,
    rare_drop_rate: i32,
    rng: &mut impl Rng,
) -> (Vec<Value>, bool) {
    let mut drops = Vec::new();
    let mut accessory_in_present_box = false;
    if drop_count == 0 {
        return (drops, false);
    }
    let normal_pool = normal_gid
        .map(|gid| locale.masterdata.resolve_live_drop_pool(gid, drop_color))
        .unwrap_or_default();
    if normal_pool.is_empty() {
        return (drops, false);
    }
    let rare_pool = rare_gid
        .map(|gid| locale.masterdata.resolve_live_drop_pool(gid, drop_color))
        .unwrap_or_default();

    for _ in 0..drop_count {
        let is_rare = !rare_pool.is_empty()
            && rare_drop_rate > 0
            && rng.gen_range(0..10_000) < rare_drop_rate;
        let pool = if is_rare { &rare_pool } else { &normal_pool };
        let picked = &pool[rng.gen_range(0..pool.len())];
        let content = Content {
            content_type: picked.content_type,
            content_id: picked.content_id,
            content_amount: picked.content_amount.max(1),
        };
        if content.content_type == CONTENT_TYPE_ACCESSORY {
            let max_box = 100 + model.user_status.accessory_box_additional.max(0);
            if model.user_accessory_by_user_accessory_id.map.len() as i32 >= max_box {
                let _ = store.add_present(user_id, content, "Live Show Drop", 30);
                accessory_in_present_box = true;
            } else {
                let _ = grant_content(store, locale, user_id, model, content);
            }
        } else {
            let _ = grant_content(store, locale, user_id, model, content);
        }
        drops.push(json!({
            "drop_color": drop_color,
            "content": content,
            "is_rare": is_rare,
            "bonus_type": null
        }));
    }

    (drops, accessory_in_present_box)
}

fn standard_drop_count(ld: &LiveDifficultyData, score: i32) -> usize {
    let mut drop_count: usize = match ld.live_difficulty_type {
        LIVE_DIFFICULTY_TYPE_NORMAL => 4,
        LIVE_DIFFICULTY_TYPE_HARD => 7,
        _ => 10,
    };
    if score >= ld.evaluation_c_score {
        drop_count += 1;
    }
    if score >= ld.evaluation_b_score {
        drop_count += 1;
    }
    if score >= ld.evaluation_a_score {
        drop_count += 1;
    }
    if score >= ld.evaluation_s_score {
        drop_count += 1;
    }
    if ld.unlock_pattern == LIVE_UNLOCK_PATTERN_STORY_ONLY {
        drop_count = (drop_count / 2).max(2);
    }
    drop_count
}

fn evaluate_live_mission(
    mission: &LiveDifficultyMission,
    ld: &LiveDifficultyData,
    score: i32,
    remaining_stamina: i32,
    total_recast: i32,
) -> bool {
    // Match Go live_type_manual_handler.go: mission.target_value can be stale for evaluation ranks,
    // so check against `ld.evaluation_*_score`.
    match mission.target_type {
        LIVE_MISSION_TYPE_CLEAR => true,
        LIVE_MISSION_TYPE_EVALUATION_S => score >= ld.evaluation_s_score,
        LIVE_MISSION_TYPE_EVALUATION_A => score >= ld.evaluation_a_score,
        LIVE_MISSION_TYPE_EVALUATION_B => score >= ld.evaluation_b_score,
        LIVE_MISSION_TYPE_EVALUATION_C => score >= ld.evaluation_c_score,
        LIVE_MISSION_TYPE_TARGET_VOLTAGE => score >= mission.target_value,
        LIVE_MISSION_TYPE_REMAINING_STAMINA => remaining_stamina >= mission.target_value,
        LIVE_MISSION_TYPE_RECAST_COUNT => total_recast >= mission.target_value,
        _ => false,
    }
}

fn build_last_play_deck_json(
    model: &UserModel,
    diff_id: i32,
    deck_id: i32,
    score: i32,
    is_cleared: bool,
    recorded_at: i64,
) -> Option<Value> {
    let deck = model
        .user_live_deck_by_id
        .get(&deck_id)
        .or_else(|| {
            model
                .user_live_deck_by_id
                .get(&model.user_status.latest_live_deck_id)
        })?;
    let cards = deck_card_slots_opt(deck);
    let suits = deck_suit_slots_opt(deck);
    let mut card_with_suit_dict: Vec<Value> = Vec::with_capacity(18);
    for idx in 0..9 {
        if let Some(cid) = cards[idx] {
            let sid = suits[idx].unwrap_or(0);
            card_with_suit_dict.push(json!(cid));
            card_with_suit_dict.push(json!(sid));
        }
    }
    let mut squad_dict: Vec<Value> = Vec::with_capacity(6);
    for squad_idx in 0..3 {
        let party_id = deck_id * 100 + (squad_idx + 1);
        if let Some(party) = model.user_live_party_by_id.get(&party_id) {
            let c_ids: Vec<i32> = [
                party.card_master_id_1,
                party.card_master_id_2,
                party.card_master_id_3,
            ]
            .into_iter()
            .flatten()
            .collect();
            let a_ids: Vec<Option<i64>> = vec![
                party.user_accessory_id_1,
                party.user_accessory_id_2,
                party.user_accessory_id_3,
            ];
            squad_dict.push(json!(squad_idx));
            squad_dict.push(json!({
                "card_master_ids": c_ids,
                "user_accessory_ids": a_ids
            }));
        }
    }
    Some(json!({
        "live_difficulty_id": diff_id,
        "voltage": score,
        "is_cleared": is_cleared,
        "recorded_at": recorded_at,
        "card_with_suit_dict": card_with_suit_dict,
        "squad_dict": squad_dict
    }))
}

pub fn handle_fetch_live_deck_select(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let diff_id = req
        .get("live_difficulty_id")
        .or_else(|| req.get("live_difficulty_master_id"))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let last_deck = if diff_id > 0 {
        store
            .get_kv(user_id, "live", &format!("last_deck_{}", diff_id))?
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Ok(json!({
        "last_play_live_difficulty_deck": last_deck
    }))
}

/// Applies deck Bond Point gains (including Center Bond Bonus) across ordered `(slot_idx, card_id)`
/// entries, returning a flat KlabDict `[card_master_id, { "reward_love_point": added }, ...]`
/// with one representative card per unique member.
#[allow(clippy::too_many_arguments)]
fn apply_deck_bond_gains(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
    panels: &[MemberLovePanel],
    live_id: i32,
    base_love_per_card: i32,
    loop_count: i32,
    ordered_slot_cards: &[(i32, i32)],
) -> Vec<Value> {
    let centers = live_center_slot_indices(locale, live_id);
    let loops = loop_count.max(1);
    let reward_center_love = if !centers.is_empty() {
        (center_bond_gain_based_on_bond_gain(base_love_per_card) * loops) / (centers.len() as i32)
    } else {
        0
    };

    let mut rep_card_order: Vec<(i32, i32)> = Vec::new();
    let mut member_rep_card: HashMap<i32, i32> = HashMap::new();
    let mut member_love_gained: HashMap<i32, i32> = HashMap::new();

    for &(slot_idx, card_id) in ordered_slot_cards {
        let Some(card_meta) = locale.masterdata.cards.get(&card_id) else {
            continue;
        };
        let member_id = card_meta.member_m_id;
        let mut gain = base_love_per_card.saturating_mul(loops);
        if centers.contains(&slot_idx) {
            gain = gain.saturating_add(reward_center_love);
        }
        if let std::collections::hash_map::Entry::Vacant(e) = member_rep_card.entry(member_id) {
            e.insert(card_id);
            rep_card_order.push((member_id, card_id));
        }
        *member_love_gained.entry(member_id).or_insert(0) += gain;
    }

    let mut member_love_statuses: Vec<Value> = Vec::with_capacity(rep_card_order.len() * 2);
    for (member_id, rep_card_id) in rep_card_order {
        let gain = member_love_gained.get(&member_id).copied().unwrap_or(0);
        let added = add_member_love_point(store, locale, user_id, model, panels, member_id, gain);
        member_love_statuses.push(json!(rep_card_id));
        member_love_statuses.push(json!({ "reward_love_point": added }));
    }
    member_love_statuses
}

pub fn handle_live_finish(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    is_tutorial: bool,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let live_score = req.get("live_score");
    let score = live_score
        .and_then(|s| s.get("current_score"))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let highest_combo = live_score
        .and_then(|s| s.get("highest_combo_count").or_else(|| s.get("max_combo")))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let remaining_stamina = live_score
        .and_then(|s| s.get("remaining_stamina"))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let is_perfect_full_combo = live_score
        .and_then(|s| s.get("is_perfect_full_combo"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let finish_status = req
        .get("live_finish_status")
        .and_then(Value::as_i64)
        .unwrap_or(LIVE_FINISH_STATUS_SUCCEEDED as i64) as i32;

    let active_req = store.get_kv(user_id, "live", "active_start_request")?;
    let active_live = store.get_kv(user_id, "live", "active_live")?;
    let is_auto_play = active_req
        .as_ref()
        .and_then(|v| v.get("is_auto_play"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    store.delete_kv(user_id, "live", "active_start_request")?;
    store.delete_kv(user_id, "live", "active_live")?;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let diff_id = active_req
        .as_ref()
        .and_then(|v| v.get("live_difficulty_id"))
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(model.user_status.last_live_difficulty_id);
    let deck_id = active_req
        .as_ref()
        .and_then(|v| v.get("deck_id"))
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(model.user_status.latest_live_deck_id);
    let story_cell_id = active_req
        .as_ref()
        .and_then(|v| v.get("cell_id"))
        .and_then(Value::as_i64)
        .map(|v| v as i32);

    let ld_opt = locale.masterdata.live_difficulties.get(&diff_id);
    let before_exp = model.user_status.exp;

    let mut uld = model
        .user_live_difficulty_by_difficulty_id
        .get(&diff_id)
        .cloned()
        .unwrap_or(UserLiveDifficulty {
            live_difficulty_id: diff_id,
            ..Default::default()
        });
    let last_best_voltage = uld.max_score;
    let already_1 = uld.cleared_difficulty_achievement_1.is_some();
    let already_2 = uld.cleared_difficulty_achievement_2.is_some();
    let already_3 = uld.cleared_difficulty_achievement_3.is_some();

    uld.is_new = false;
    uld.is_autoplay = is_auto_play;
    uld.play_count += 1;

    if is_tutorial {
        let clear_count = uld.clear_count;
        model
            .user_live_difficulty_by_difficulty_id
            .insert(diff_id, uld);
        store.save_user_model(user_id, &model, &panels)?;
        return Ok(json!({
            "live_result": {
                "live_difficulty_master_id": diff_id,
                "live_deck_id": deck_id,
                "standard_drops": [],
                "additional_drops": [],
                "gimmick_drops": [],
                "member_love_statuses": [],
                "mvp": null,
                "partner": null,
                "live_result_achievements": [
                    1, { "position": 1, "is_already_achieved": already_1, "is_currently_achieved": false },
                    2, { "position": 2, "is_already_achieved": already_2, "is_currently_achieved": false },
                    3, { "position": 3, "is_already_achieved": already_3, "is_currently_achieved": false }
                ],
                "live_result_achievement_status": {
                    "clear_count": clear_count,
                    "got_voltage": score,
                    "remaining_stamina": remaining_stamina
                },
                "voltage": score,
                "last_best_voltage": last_best_voltage,
                "before_user_exp": before_exp,
                "gain_user_exp": 0,
                "is_reward_accessory_in_present_box": false,
                "active_event_result": null,
                "live_result_tower": null,
                "live_result_member_guild": null,
                "live_finish_status": finish_status
            },
            "user_model_diff": model
        }));
    }

    if cfg.resource_config().consume_lp
        && let Some(ld) = ld_opt
        && ld.consumed_lp > 0
    {
        add_user_lp(locale, &mut model, -ld.consumed_lp);
    }

    let is_cleared = finish_status == LIVE_FINISH_STATUS_SUCCEEDED;
    let now = Utc::now().timestamp();
    if let Some(last_deck_json) =
        build_last_play_deck_json(&model, diff_id, deck_id, score, is_cleared, now)
    {
        let _ = store.set_kv(user_id, "live", &format!("last_deck_{}", diff_id), &last_deck_json);
    }

    let mut cur_achieved = [false; 4];
    let mut gain_exp = 0i32;
    let mut standard_drops: Vec<Value> = Vec::new();
    let mut additional_drops: Vec<Value> = Vec::new();
    let mut gimmick_drops: Vec<Value> = Vec::new();
    let mut is_acc_in_present = false;
    let mut member_love_statuses: Vec<Value> = Vec::new();
    let mut mvp_json = Value::Null;
    let mut active_event_result = Value::Null;

    let card_stats = parse_klab_dict_pairs(live_score.and_then(|s| s.get("card_stat_dict")));
    let result_notes = parse_klab_dict_pairs(live_score.and_then(|s| s.get("result_dict")));

    if is_cleared {
        if let Some(cid) = story_cell_id
            && cid > 0
        {
            model.user_story_main_by_story_main_id.insert(
                cid,
                UserStoryMain {
                    story_main_master_id: cid,
                },
            );
        }

        uld.clear_count += 1;
        uld.enable_autoplay = true;
        if score > uld.max_score {
            uld.max_score = score;
        }
        if highest_combo > uld.max_combo {
            uld.max_combo = highest_combo;
        }
        if is_perfect_full_combo {
            uld.is_full_combo = true;
        }
        if score > model.user_status.live_max_score {
            model.user_status.live_max_score = score;
            model.user_status.max_score_live_difficulty_master_id = Some(diff_id);
        }
        if highest_combo > model.user_status.live_max_combo {
            model.user_status.live_max_combo = highest_combo;
            model.user_status.max_combo_live_difficulty_master_id = Some(diff_id);
        }

        // Evaluate all 3 live difficulty achievement missions and grant first-clear rewards.
        let total_recast: i32 = card_stats
            .iter()
            .map(|(_, st)| {
                st.get("recast_squad_effect_count")
                    .and_then(Value::as_i64)
                    .unwrap_or(0) as i32
            })
            .sum();
        if let Some(ld) = ld_opt {
            for mission in &ld.missions {
                let pos = mission.position;
                if !(1..=3).contains(&pos) {
                    continue;
                }
                if !evaluate_live_mission(mission, ld, score, remaining_stamina, total_recast) {
                    continue;
                }
                cur_achieved[pos as usize] = true;
                let was_already = match pos {
                    1 => already_1,
                    2 => already_2,
                    3 => already_3,
                    _ => true,
                };
                if !was_already {
                    if mission.reward.content_amount > 0 {
                        let _ = grant_content(
                            store,
                            locale,
                            user_id,
                            &mut model,
                            Content {
                                content_type: mission.reward.content_type,
                                content_id: mission.reward.content_id,
                                content_amount: mission.reward.content_amount,
                            },
                        );
                    }
                    match pos {
                        1 => uld.cleared_difficulty_achievement_1 = Some(1),
                        2 => uld.cleared_difficulty_achievement_2 = Some(2),
                        3 => uld.cleared_difficulty_achievement_3 = Some(3),
                        _ => {}
                    }
                }
            }
        }

        // EXP
        gain_exp = ld_opt.map(|d| d.reward_user_exp).unwrap_or(100);
        add_user_exp(locale, &mut model, gain_exp);

        // Standard, Additional, and Gimmick Drops
        if let Some(ld) = ld_opt {
            let mut rng = rand::thread_rng();
            let (drop_gid, rare_gid) = resolve_live_drop_groups(locale, ld);
            let std_count = standard_drop_count(ld, score);
            let (sd, sd_acc) = roll_live_drops(
                store,
                locale,
                user_id,
                &mut model,
                drop_gid,
                rare_gid,
                NOTE_DROP_COLOR_BRONZE,
                std_count,
                ld.rare_drop_rate,
                &mut rng,
            );
            standard_drops = sd;
            is_acc_in_present |= sd_acc;

            // Additional drops based on deck total Technique vs bottom_technique.
            let mut total_technique: i32 = card_stats
                .iter()
                .map(|(_, st)| {
                    st.get("base_parameter")
                        .and_then(|bp| bp.get("technique"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0) as i32
                })
                .sum();
            let mut add_count = 0usize;
            let decay = ld.additional_drop_decay_technique.max(1);
            let max_add = ld.additional_drop_max_count.max(0) as usize;
            while total_technique > ld.bottom_technique && add_count < max_add {
                total_technique -= decay;
                add_count += 1;
            }
            if add_count > 0 {
                let (add_gid, add_rare_gid) = if ld.unlock_pattern == LIVE_UNLOCK_PATTERN_DAILY {
                    (drop_gid, rare_gid)
                } else {
                    (
                        ld.additional_drop_content_group_id,
                        ld.additional_rare_drop_content_group_id,
                    )
                };
                let (ad, ad_acc) = roll_live_drops(
                    store,
                    locale,
                    user_id,
                    &mut model,
                    add_gid,
                    add_rare_gid,
                    NOTE_DROP_COLOR_BRONZE,
                    add_count,
                    ld.rare_drop_rate,
                    &mut rng,
                );
                additional_drops = ad;
                is_acc_in_present |= ad_acc;
            }

            // Gimmick drops from hit notes marked with `note_random_drop_color != 99`.
            if let Some(note_drop_gid) = ld.note_drop_group_id
                && let Some(notes) = active_live
                    .as_ref()
                    .and_then(|l| l.get("live_stage"))
                    .and_then(|s| s.get("live_notes"))
                    .and_then(Value::as_array)
            {
                let judge_by_note: HashMap<i32, i32> = result_notes
                    .iter()
                    .map(|&(nid, v)| {
                        (
                            nid,
                            v.get("judge_type").and_then(Value::as_i64).unwrap_or(0) as i32,
                        )
                    })
                    .collect();
                for note in notes {
                    let color = note
                        .get("note_random_drop_color")
                        .and_then(Value::as_i64)
                        .unwrap_or(NOTE_DROP_COLOR_NON as i64) as i32;
                    if color == NOTE_DROP_COLOR_NON {
                        continue;
                    }
                    let note_id = note.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
                    let judge = judge_by_note.get(&note_id).copied().unwrap_or(0);
                    if judge >= JUDGE_TYPE_BAD {
                        let (mut gd, gd_acc) = roll_live_drops(
                            store,
                            locale,
                            user_id,
                            &mut model,
                            Some(note_drop_gid),
                            None,
                            color,
                            1,
                            0,
                            &mut rng,
                        );
                        gimmick_drops.append(&mut gd);
                        is_acc_in_present |= gd_acc;
                    }
                }
            }
        }

        // MVP calculation + card play stats + ordered deck slots for Bond Points.
        let mut best_mvp: Option<(i32, i32, i32, i32)> = None;
        let mut ordered_slot_cards: Vec<(i32, i32)> = Vec::new();
        for &(slot_idx, stat) in &card_stats {
            let card_id = stat
                .get("card_master_id")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            if card_id <= 0 {
                continue;
            }
            let got_voltage = stat
                .get("got_voltage")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let skill_triggered = stat
                .get("skill_triggered_count")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let appeal_count = stat
                .get("appeal_count")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;

            if best_mvp.is_none_or(|(_, best_v, _, _)| got_voltage > best_v) {
                best_mvp = Some((card_id, got_voltage, skill_triggered, appeal_count));
            }
            ordered_slot_cards.push((slot_idx, card_id));
        }

        // Fallback to active deck slots if synthetic request omitted `card_stat_dict`.
        if ordered_slot_cards.is_empty()
            && let Some(deck) = model
                .user_live_deck_by_id
                .get(&deck_id)
                .or_else(|| {
                    model
                        .user_live_deck_by_id
                        .get(&model.user_status.latest_live_deck_id)
                })
        {
            for (idx, cid_opt) in deck_card_slots_opt(deck).into_iter().enumerate() {
                if let Some(cid) = cid_opt
                    && cid > 0
                {
                    ordered_slot_cards.push((idx as i32, cid));
                }
            }
        }
        if best_mvp.is_none()
            && let Some(&(_, first_card_id)) = ordered_slot_cards.first()
        {
            best_mvp = Some((first_card_id, score.max(1), 0, 1));
        }
        if let Some((cid, gv, stc, ac)) = best_mvp {
            mvp_json = json!({
                "card_master_id": cid,
                "get_voltage": gv,
                "skill_triggered_count": stc,
                "appeal_count": ac
            });
        }

        // Bond points for all members in the played deck (with center bonus).
        let (live_id, base_love) = ld_opt
            .map(|d| (d.live_id, d.reward_base_love_point))
            .unwrap_or((10001, 12));
        member_love_statuses = apply_deck_bond_gains(
            store,
            locale,
            user_id,
            &mut model,
            &panels,
            live_id,
            base_love,
            1,
            &ordered_slot_cards,
        );
    } else if finish_status == LIVE_FINISH_STATUS_FAILURE {
        uld.not_cleared_count += 1;
    } else {
        uld.cancel_count += 1;
    }

    let clear_count = uld.clear_count;
    model
        .user_live_difficulty_by_difficulty_id
        .insert(diff_id, uld);

    // Missions
    crate::missions::record_mission_progress(
        locale,
        &mut model,
        MISSION_CLEAR_CONDITION_TYPE_COUNT_PLAY_LIVE,
        1,
    );
    if is_cleared {
        crate::missions::record_mission_progress(
            locale,
            &mut model,
            MISSION_CLEAR_CONDITION_TYPE_COUNT_CLEARED_LIVE,
            1,
        );
        if is_perfect_full_combo {
            crate::missions::record_mission_progress(
                locale,
                &mut model,
                MISSION_CLEAR_CONDITION_TYPE_COUNT_PERFECT_FULL_COMBO,
                1,
            );
        }
    }
    let is_daily_song = ld_opt.is_some_and(|ld| {
        ld.unlock_pattern == LIVE_UNLOCK_PATTERN_DAILY
            || locale
                .masterdata
                .live_dailies
                .values()
                .any(|d| d.live_id == ld.live_id)
    });
    if is_daily_song {
        crate::missions::record_mission_progress(
            locale,
            &mut model,
            MISSION_CLEAR_CONDITION_TYPE_COUNT_PLAY_LIVE_DAILY_MUSIC,
            1,
        );
        if is_cleared {
            crate::missions::record_mission_progress(
                locale,
                &mut model,
                MISSION_CLEAR_CONDITION_TYPE_COUNT_CLEARED_LIVE_DAILY_MUSIC,
                1,
            );
        }
    }

    if is_cleared {
        let _ = store.record_steady_voltage_score(user_id, diff_id, score);
        if cfg.resource_config().consume_daily_live_limit
            && let Some(ld) = ld_opt
            && ld.unlock_pattern == LIVE_UNLOCK_PATTERN_DAILY
        {
            let now_utc = Utc::now();
            let (weekday, _) = crate::login_bonus::compute_weekday_state(cfg, now_utc);
            let day_key = crate::login_bonus::server_day_key(cfg, now_utc);
            if let Some(daily) = locale
                .masterdata
                .live_dailies
                .values()
                .find(|d| d.live_id == ld.live_id && d.weekday == weekday)
                .or_else(|| {
                    locale
                        .masterdata
                        .live_dailies
                        .values()
                        .find(|d| d.live_id == ld.live_id)
                })
            {
                let _ = store.increment_live_daily_play(user_id, daily.id, &day_key, 1);
            }
        }
        let _ = crate::events::record_voltage_ranking_if_best(
            store,
            locale,
            user_id,
            &model,
            &panels,
            diff_id,
            deck_id,
            score,
        );
        let use_booster = active_req
            .as_ref()
            .and_then(|v| v.get("live_event_marathon_status"))
            .and_then(|s| s.get("is_use_event_marathon_booster"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Ok(ev_res) = crate::events::apply_active_event_live_result(
            store,
            locale,
            cfg,
            user_id,
            &mut model,
            diff_id,
            deck_id,
            score,
            false,
            1,
            use_booster,
        ) {
            active_event_result = ev_res;
        }
    }

    let mut live_result_tower = Value::Null;
    if let Some(tl) = active_live.as_ref().and_then(|v| v.get("tower_live")) {
        let tower_id = tl.get("tower_id").and_then(Value::as_i64).unwrap_or(0) as i32;
        let floor_no = tl.get("floor_no").and_then(Value::as_i64).unwrap_or(0) as i32;
        let start_voltage = tl.get("start_voltage").and_then(Value::as_i64).unwrap_or(0) as i32;
        if tower_id > 0 && floor_no > 0 {
            let target_score = live_score
                .and_then(|s| s.get("target_score"))
                .and_then(Value::as_i64)
                .map(|v| v as i32)
                .or_else(|| {
                    locale
                        .masterdata
                        .towers
                        .get(&tower_id)
                        .and_then(|t| t.floors.iter().find(|f| f.floor_no == floor_no))
                        .and_then(|f| f.target_voltage)
                })
                .unwrap_or(0);
            let used_cards: Vec<i32> = card_stats
                .iter()
                .filter_map(|(_, st)| {
                    st.get("card_master_id")
                        .and_then(Value::as_i64)
                        .map(|v| v as i32)
                })
                .collect();
            live_result_tower = crate::tower::record_tower_live_finish(
                store,
                locale,
                user_id,
                &mut model,
                tower_id,
                floor_no,
                score,
                target_score,
                start_voltage,
                finish_status,
                &used_cards,
            )?;
        }
    }

    store.save_user_model(user_id, &model, &panels)?;

    info!(
        user_id,
        diff_id,
        score,
        finish_status,
        is_cleared,
        gain_exp,
        standard_drops = standard_drops.len(),
        additional_drops = additional_drops.len(),
        gimmick_drops = gimmick_drops.len(),
        achievements = ?[cur_achieved[1], cur_achieved[2], cur_achieved[3]],
        has_mvp = !mvp_json.is_null(),
        "live/finish completed"
    );

    Ok(json!({
        "live_result": {
            "live_difficulty_master_id": diff_id,
            "live_deck_id": deck_id,
            "standard_drops": standard_drops,
            "additional_drops": additional_drops,
            "gimmick_drops": gimmick_drops,
            "member_love_statuses": member_love_statuses,
            "mvp": mvp_json,
            "partner": null,
            "live_result_achievements": [
                1, { "position": 1, "is_already_achieved": already_1, "is_currently_achieved": cur_achieved[1] },
                2, { "position": 2, "is_already_achieved": already_2, "is_currently_achieved": cur_achieved[2] },
                3, { "position": 3, "is_already_achieved": already_3, "is_currently_achieved": cur_achieved[3] }
            ],
            "live_result_achievement_status": {
                "clear_count": clear_count,
                "got_voltage": score,
                "remaining_stamina": remaining_stamina
            },
            "voltage": score,
            "last_best_voltage": last_best_voltage,
            "before_user_exp": before_exp,
            "gain_user_exp": gain_exp,
            "is_reward_accessory_in_present_box": is_acc_in_present,
            "active_event_result": active_event_result,
            "live_result_tower": live_result_tower,
            "live_result_member_guild": null,
            "live_finish_status": finish_status
        },
        "user_model_diff": model
    }))
}

/// Dedicated `/live/skip` handler matching Go `subsystem/user_live/skip_live.go`.
pub fn handle_live_skip(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let diff_id = req
        .get("live_difficulty_master_id")
        .or_else(|| req.get("live_difficulty_id"))
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(model.user_status.last_live_difficulty_id);
    let deck_id = req
        .get("deck_id")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(model.user_status.latest_live_deck_id);
    let ticket_use_count = req
        .get("ticket_use_count")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(1)
        .clamp(1, 100);
    let use_booster = req
        .get("live_event_marathon_status")
        .and_then(|s| s.get("is_use_event_marathon_booster"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    model.user_status.last_live_difficulty_id = diff_id;
    let ld_opt = locale.masterdata.live_difficulties.get(&diff_id);

    if cfg.resource_config().consume_skip_ticket {
        let skip_ticket_id = ld_opt.and_then(|d| d.skip_master_id).unwrap_or(16001);
        let owned = model
            .user_live_skip_ticket_by_id
            .get(&skip_ticket_id)
            .map(|t| t.amount)
            .unwrap_or(0);
        let spend = ticket_use_count.min(owned.max(0));
        if spend > 0 {
            let next_amt = store.add_content(
                user_id,
                Content {
                    content_type: CONTENT_TYPE_LIVE_SKIP_TICKET,
                    content_id: skip_ticket_id,
                    content_amount: -spend,
                },
            )?;
            sync_content_into_model(&mut model, CONTENT_TYPE_LIVE_SKIP_TICKET, skip_ticket_id, next_amt);
        }
    }

    if cfg.resource_config().consume_lp
        && let Some(ld) = ld_opt
        && ld.consumed_lp > 0
    {
        add_user_lp(locale, &mut model, -(ld.consumed_lp * ticket_use_count));
    }
    if cfg.resource_config().consume_daily_live_limit
        && let Some(ld) = ld_opt
        && ld.unlock_pattern == LIVE_UNLOCK_PATTERN_DAILY
    {
        let now_utc = Utc::now();
        let (weekday, _) = crate::login_bonus::compute_weekday_state(cfg, now_utc);
        let day_key = crate::login_bonus::server_day_key(cfg, now_utc);
        if let Some(daily) = locale
            .masterdata
            .live_dailies
            .values()
            .find(|d| d.live_id == ld.live_id && d.weekday == weekday)
            .or_else(|| {
                locale
                    .masterdata
                    .live_dailies
                    .values()
                    .find(|d| d.live_id == ld.live_id)
            })
        {
            let _ = store.increment_live_daily_play(user_id, daily.id, &day_key, ticket_use_count);
        }
    }

    let gain_exp = ld_opt
        .map(|d| d.reward_user_exp.saturating_mul(ticket_use_count))
        .unwrap_or(0);
    add_user_exp(locale, &mut model, gain_exp);

    let mut drops_packs: Vec<Value> = Vec::with_capacity(ticket_use_count as usize);
    let mut is_acc_in_present = false;
    if let Some(ld) = ld_opt {
        let mut rng = rand::thread_rng();
        let (drop_gid, rare_gid) = resolve_live_drop_groups(locale, ld);
        let (add_gid, add_rare_gid) = if ld.unlock_pattern == LIVE_UNLOCK_PATTERN_DAILY {
            (drop_gid, rare_gid)
        } else {
            (
                ld.additional_drop_content_group_id,
                ld.additional_rare_drop_content_group_id,
            )
        };
        let std_count = standard_drop_count(ld, ld.evaluation_s_score);
        for i in 1..=ticket_use_count {
            let (sd, sd_acc) = roll_live_drops(
                store,
                locale,
                user_id,
                &mut model,
                drop_gid,
                rare_gid,
                NOTE_DROP_COLOR_BRONZE,
                std_count,
                ld.rare_drop_rate,
                &mut rng,
            );
            is_acc_in_present |= sd_acc;

            let rounded_up = i % 2 == 0;
            let add_count = if rounded_up {
                ((ld.additional_drop_max_count.max(0) + 1) / 2) as usize
            } else {
                (ld.additional_drop_max_count.max(0) / 2) as usize
            };
            let (ad, ad_acc) = roll_live_drops(
                store,
                locale,
                user_id,
                &mut model,
                add_gid,
                add_rare_gid,
                NOTE_DROP_COLOR_BRONZE,
                add_count,
                ld.rare_drop_rate,
                &mut rng,
            );
            is_acc_in_present |= ad_acc;

            drops_packs.push(json!({
                "standard_drops": sd,
                "additional_drops": ad
            }));
        }
    }

    let mut ordered_slot_cards: Vec<(i32, i32)> = Vec::new();
    if let Some(deck) = model
        .user_live_deck_by_id
        .get(&deck_id)
        .or_else(|| {
            model
                .user_live_deck_by_id
                .get(&model.user_status.latest_live_deck_id)
        })
    {
        for (idx, cid_opt) in deck_card_slots_opt(deck).into_iter().enumerate() {
            if let Some(cid) = cid_opt
                && cid > 0
            {
                ordered_slot_cards.push((idx as i32, cid));
            }
        }
    }
    let (live_id, base_love) = ld_opt
        .map(|d| (d.live_id, d.reward_base_love_point))
        .unwrap_or((10001, 12));
    let member_love_statuses = apply_deck_bond_gains(
        store,
        locale,
        user_id,
        &mut model,
        &panels,
        live_id,
        base_love,
        ticket_use_count,
        &ordered_slot_cards,
    );

    let score_for_event = ld_opt.map(|d| d.evaluation_s_score).unwrap_or(0);
    let active_event_result = crate::events::apply_active_event_live_result(
        store,
        locale,
        cfg,
        user_id,
        &mut model,
        diff_id,
        deck_id,
        score_for_event,
        true,
        ticket_use_count,
        use_booster,
    )
    .unwrap_or(Value::Null);

    crate::missions::record_mission_progress(
        locale,
        &mut model,
        MISSION_CLEAR_CONDITION_TYPE_COUNT_PLAY_LIVE,
        ticket_use_count,
    );
    crate::missions::record_mission_progress(
        locale,
        &mut model,
        MISSION_CLEAR_CONDITION_TYPE_COUNT_CLEARED_LIVE,
        ticket_use_count,
    );
    let is_daily_song = ld_opt.is_some_and(|ld| {
        ld.unlock_pattern == LIVE_UNLOCK_PATTERN_DAILY
            || locale
                .masterdata
                .live_dailies
                .values()
                .any(|d| d.live_id == ld.live_id)
    });
    if is_daily_song {
        crate::missions::record_mission_progress(
            locale,
            &mut model,
            MISSION_CLEAR_CONDITION_TYPE_COUNT_PLAY_LIVE_DAILY_MUSIC,
            ticket_use_count,
        );
        crate::missions::record_mission_progress(
            locale,
            &mut model,
            MISSION_CLEAR_CONDITION_TYPE_COUNT_CLEARED_LIVE_DAILY_MUSIC,
            ticket_use_count,
        );
    }

    store.save_user_model(user_id, &model, &panels)?;

    info!(
        user_id,
        diff_id,
        deck_id,
        ticket_use_count,
        gain_exp,
        drops_packs = drops_packs.len(),
        "live/skip completed"
    );

    Ok(json!({
        "skip_live_result": {
            "live_difficulty_master_id": diff_id,
            "live_deck_id": deck_id,
            "drops": drops_packs,
            "member_love_statuses": member_love_statuses,
            "gain_user_exp": gain_exp,
            "is_reward_accessory_in_present_box": is_acc_in_present,
            "active_event_result": active_event_result,
            "live_result_member_guild": null
        },
        "user_model_diff": model
    }))
}

pub fn handle_navi_tap_love_point(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let member_id = req
        .get("member_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let gain = if model.user_status.tutorial_phase == TUTORIAL_PHASE_LOVE_POINT_UP {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_TRAINING_LEVEL_UP;
        // Large bond gains during the tutorial stall the client popup sequence; match Go default.
        20
    } else {
        cfg.tap_bond_gain
    };
    let _ = add_member_love_point(store, locale, user_id, &mut model, &panels, member_id, gain);
    if cfg.resource_config().consume_navi_tap && model.user_status.navi_tap_count > 0 {
        model.user_status.navi_tap_count -= 1;
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_set_profile(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let check_text = |s: &str| locale.serverdata.contains_ng_word(s);
    if let Some(name) = req.get("name").and_then(Value::as_str) {
        if check_text(name) {
            return Ok((
                json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_NAME_CONTAINS_NG_WORD }),
                1,
            ));
        }
        model.user_status.name = LocalizedText::new(name);
    }
    if let Some(nick) = req.get("nickname").and_then(Value::as_str) {
        if check_text(nick) {
            return Ok((
                json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_NICKNAME_CONTAINS_NG_WORD }),
                1,
            ));
        }
        model.user_status.nickname = LocalizedText::new(nick);
    }
    if let Some(msg) = req.get("message").and_then(Value::as_str) {
        if check_text(msg) {
            return Ok((
                json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_MESSAGE_CONTAINS_NG_WORD }),
                1,
            ));
        }
        model.user_status.message = LocalizedText::new(msg);
    }
    if let Some(device_token) = req.get("device_token").and_then(Value::as_str) {
        model.user_status.device_token = device_token.to_string();
    }

    crate::missions::record_mission_progress(
        locale,
        &mut model,
        MISSION_CLEAR_CONDITION_TYPE_COUNT_EDIT_PROFILE,
        1,
    );
    store.save_user_model(user_id, &model, &panels)?;
    Ok((json!({ "user_model": model }), 0))
}

pub fn handle_set_profile_birthday(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let month = req.get("month").and_then(Value::as_i64).unwrap_or(0) as i32;
    let day = req.get("day").and_then(Value::as_i64).unwrap_or(0) as i32;

    if !(1..=12).contains(&month) {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_BIRTHDAY_VALIDATE_ERROR_MONTH }),
            1,
        ));
    }
    if !(1..=31).contains(&day) {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_BIRTHDAY_VALIDATE_ERROR_DAY }),
            1,
        ));
    }

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    model.user_status.birth_month = Some(month);
    model.user_status.birth_day = Some(day);
    if model.user_status.tutorial_phase == TUTORIAL_PHASE_NAME_INPUT {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_CORE_PLAYABLE;
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok((json!({ "user_model": model }), 0))
}

pub fn handle_set_favorite_member(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if let Some(mid) = req.get("member_master_id").and_then(Value::as_i64) {
        let member_id = mid as i32;
        model.user_status.favorite_member_id = member_id;
        if model.user_status.tutorial_phase == TUTORIAL_PHASE_FAVORIATE_MEMBER {
            model.user_status.tutorial_phase = TUTORIAL_PHASE_LOVE_POINT_UP;
            // Starter SR formula matches Go handler/communication_member/set_favorite_member.go.
            let initial_sr = 100_002_001 + member_id * 10_000;
            grant_content(
                store,
                locale,
                user_id,
                &mut model,
                Content {
                    content_type: CONTENT_TYPE_CARD,
                    content_id: initial_sr,
                    content_amount: 1,
                },
            )?;
            model.user_status.recommend_card_master_id = initial_sr;
        }
        store.save_user_model(user_id, &model, &panels)?;
    }
    Ok(json!({ "user_model": model }))
}

pub fn handle_level_up_card(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let card_id = req.get("card_master_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let additional = req
        .get("additional_level")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .max(0) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if model.user_status.tutorial_phase == TUTORIAL_PHASE_TRAINING_LEVEL_UP {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_TRAINING_ACTIVATE_CELL;
    }
    let mut old_level = 1i32;
    let mut new_level = 1i32;
    if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
        old_level = card.level;
        card.level = card.level.saturating_add(additional);
        new_level = card.level;
    }
    if cfg.resource_config().consume_practice_items
        && new_level > old_level
        && let Some(mc) = locale.masterdata.cards.get(&card_id)
        && let Some(levels) = locale.masterdata.card_levels.get(&mc.card_rarity_type)
    {
        let exp_for = |lvl: i32| {
            levels
                .iter()
                .find(|e| e.level == lvl)
                .map(|e| e.exp)
                .unwrap_or(0)
        };
        let gold_for = |lvl: i32| {
            levels
                .iter()
                .find(|e| e.level == lvl)
                .map(|e| e.game_money)
                .unwrap_or(0)
        };
        let exp_cost = (exp_for(new_level) - exp_for(old_level)).max(0);
        let gold_cost = (gold_for(new_level) - gold_for(old_level)).max(0);
        model.user_status.card_exp = (model.user_status.card_exp - exp_cost).max(0);
        model.user_status.game_money = (model.user_status.game_money - gold_cost).max(0);
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model_diff": model }))
}

pub fn handle_fetch_training_tree(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let card_id = req.get("card_master_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let now = Utc::now().timestamp();
    let cells = store.list_training_tree_cells(user_id, card_id)?;
    let list: Vec<Value> = cells
        .into_iter()
        .map(|cid| json!({ "cell_id": cid, "activated_at": now }))
        .collect();
    Ok(json!({
        "user_card_training_tree_cell_list": list
    }))
}

pub fn handle_activate_training_tree_cell(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let card_id = req.get("card_master_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let cell_ids: Vec<i32> = req
        .get("cell_master_ids")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_i64).map(|v| v as i32).collect())
        .unwrap_or_default();

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if model.user_status.tutorial_phase == TUTORIAL_PHASE_TRAINING_ACTIVATE_CELL {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_DECK_EDIT;
    }

    let now = Utc::now().timestamp();
    let prev_count = model
        .user_card_by_card_id
        .get(&card_id)
        .map(|c| c.training_activated_cell_count)
        .unwrap_or(0);
    let mut granted_contents: Vec<Content> = Vec::new();
    let mut total_cells = 0usize;

    if let Some(master_card) = locale.masterdata.cards.get(&card_id)
        && let Some(tree) = locale.masterdata.training_trees.get(&master_card.training_tree_m_id)
        && let Some(mapping) = locale.masterdata.training_tree_mappings.get(&tree.mapping_m_id)
        && let Some(cell_contents) = locale
            .masterdata
            .training_tree_cell_contents
            .get(&mapping.cell_content_m_id)
    {
        total_cells = cell_contents.len();
        let cell_by_id: HashMap<i32, &idolfestive_gamedata::TrainingTreeCellContentData> =
            cell_contents.iter().map(|c| (c.cell_id, c)).collect();

        for &cid in &cell_ids {
            let Some(cell) = cell_by_id.get(&cid) else {
                continue;
            };
            if cfg.resource_config().consume_practice_items
                && let Some(cost_items) = locale
                    .masterdata
                    .training_tree_item_sets
                    .get(&cell.item_set_m_id)
            {
                for cost in cost_items {
                    if cost.content_type == CONTENT_TYPE_GAME_MONEY {
                        model.user_status.game_money =
                            (model.user_status.game_money - cost.content_amount).max(0);
                    } else if cost.content_type == CONTENT_TYPE_SNS_COIN {
                        model.user_status.free_sns_coin =
                            (model.user_status.free_sns_coin - cost.content_amount).max(0);
                    } else if cost.content_amount > 0 {
                        let new_amt = store.add_content(
                            user_id,
                            Content {
                                content_type: cost.content_type,
                                content_id: cost.content_id,
                                content_amount: -cost.content_amount,
                            },
                        )?;
                        sync_content_into_model(
                            &mut model,
                            cost.content_type,
                            cost.content_id,
                            new_amt,
                        );
                    }
                }
            }
            match cell.training_tree_cell_type {
                TRAINING_TREE_CELL_TYPE_PARAMETER => {
                    if let Some(param) = tree
                        .params
                        .iter()
                        .find(|p| p.training_content_no == cell.training_content_no)
                        && let Some(card) = model.user_card_by_card_id.get_mut(&card_id)
                    {
                        match param.training_content_type {
                            TRAINING_CONTENT_TYPE_STAMINA => {
                                card.training_life = card.training_life.saturating_add(param.value);
                            }
                            TRAINING_CONTENT_TYPE_APPEAL => {
                                card.training_attack =
                                    card.training_attack.saturating_add(param.value);
                            }
                            TRAINING_CONTENT_TYPE_TECHNIQUE => {
                                card.training_dexterity =
                                    card.training_dexterity.saturating_add(param.value);
                            }
                            _ => {}
                        }
                    }
                }
                TRAINING_TREE_CELL_TYPE_VOICE => {
                    if let Some(&voice_id) = tree.voice_ids.get(cell.training_content_no as usize) {
                        granted_contents.push(Content {
                            content_type: CONTENT_TYPE_VOICE,
                            content_id: voice_id,
                            content_amount: 1,
                        });
                    }
                }
                TRAINING_TREE_CELL_TYPE_STORY => {
                    if let Some(&story_id) = tree.story_sides.get(&TRAINING_CONTENT_TYPE_STORY) {
                        granted_contents.push(Content {
                            content_type: CONTENT_TYPE_STORY_SIDE,
                            content_id: story_id,
                            content_amount: 1,
                        });
                    }
                }
                TRAINING_TREE_CELL_TYPE_AWAKENING => {
                    if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
                        card.is_awakening = true;
                        card.is_awakening_image = true;
                    }
                    if let Some(&story_id) = tree.story_sides.get(&TRAINING_CONTENT_TYPE_AWAKENING) {
                        granted_contents.push(Content {
                            content_type: CONTENT_TYPE_STORY_SIDE,
                            content_id: story_id,
                            content_amount: 1,
                        });
                    }
                }
                TRAINING_TREE_CELL_TYPE_SUIT => {
                    if let Some(&suit_id) = tree.suit_m_ids.get(cell.training_content_no as usize) {
                        granted_contents.push(Content {
                            content_type: CONTENT_TYPE_SUIT,
                            content_id: suit_id,
                            content_amount: 1,
                        });
                    }
                }
                TRAINING_TREE_CELL_TYPE_CARD_ACTIVE_SKILL_ORIGIN_INCREASE => {
                    if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
                        card.active_skill_level += 1;
                    }
                }
                TRAINING_TREE_CELL_TYPE_CARD_PASSIVE_SKILL_ADDITIONAL_EXPANSION_SLOT => {
                    if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
                        card.max_free_passive_skill += 1;
                    }
                }
                TRAINING_TREE_CELL_TYPE_CARD_PASSIVE_SKILL_ORIGIN_INCREASE => {
                    if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
                        card.passive_skill_a_level += 1;
                    }
                }
                _ => {}
            }
        }

        let next_count = prev_count.saturating_add(cell_ids.len() as i32);
        for reward in &tree.progress_rewards {
            if reward.activate_num > prev_count && reward.activate_num <= next_count {
                granted_contents.push(Content {
                    content_type: reward.reward.content_type,
                    content_id: reward.reward.content_id,
                    content_amount: reward.reward.content_amount,
                });
            }
        }
    }

    for content in granted_contents {
        grant_content(store, locale, user_id, &mut model, content)?;
    }

    if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
        card.training_activated_cell_count = card
            .training_activated_cell_count
            .saturating_add(cell_ids.len() as i32);
        if total_cells > 0 && card.training_activated_cell_count + 1 >= total_cells as i32 {
            card.is_all_training_activated = true;
        }
    }

    store.add_training_tree_cells(user_id, card_id, &cell_ids)?;
    store.save_user_model(user_id, &model, &panels)?;

    let cell_list: Vec<Value> = cell_ids
        .into_iter()
        .map(|cid| {
            json!({
                "cell_id": cid,
                "activated_at": now
            })
        })
        .collect();
    Ok(json!({
        "user_card_training_tree_cell_list": cell_list,
        "user_model_diff": model
    }))
}

fn deck_card_slot(deck: &UserLiveDeck, pos_1_based: usize) -> Option<i32> {
    match pos_1_based {
        1 => deck.card_master_id_1,
        2 => deck.card_master_id_2,
        3 => deck.card_master_id_3,
        4 => deck.card_master_id_4,
        5 => deck.card_master_id_5,
        6 => deck.card_master_id_6,
        7 => deck.card_master_id_7,
        8 => deck.card_master_id_8,
        9 => deck.card_master_id_9,
        _ => None,
    }
}

fn set_deck_card_slot(deck: &mut UserLiveDeck, pos_1_based: usize, val: Option<i32>) {
    match pos_1_based {
        1 => deck.card_master_id_1 = val,
        2 => deck.card_master_id_2 = val,
        3 => deck.card_master_id_3 = val,
        4 => deck.card_master_id_4 = val,
        5 => deck.card_master_id_5 = val,
        6 => deck.card_master_id_6 = val,
        7 => deck.card_master_id_7 = val,
        8 => deck.card_master_id_8 = val,
        9 => deck.card_master_id_9 = val,
        _ => {}
    }
}

fn deck_suit_slot(deck: &UserLiveDeck, pos_1_based: usize) -> Option<i32> {
    match pos_1_based {
        1 => deck.suit_master_id_1,
        2 => deck.suit_master_id_2,
        3 => deck.suit_master_id_3,
        4 => deck.suit_master_id_4,
        5 => deck.suit_master_id_5,
        6 => deck.suit_master_id_6,
        7 => deck.suit_master_id_7,
        8 => deck.suit_master_id_8,
        9 => deck.suit_master_id_9,
        _ => None,
    }
}

fn set_deck_suit_slot(deck: &mut UserLiveDeck, pos_1_based: usize, val: Option<i32>) {
    match pos_1_based {
        1 => deck.suit_master_id_1 = val,
        2 => deck.suit_master_id_2 = val,
        3 => deck.suit_master_id_3 = val,
        4 => deck.suit_master_id_4 = val,
        5 => deck.suit_master_id_5 = val,
        6 => deck.suit_master_id_6 = val,
        7 => deck.suit_master_id_7 = val,
        8 => deck.suit_master_id_8 = val,
        9 => deck.suit_master_id_9 = val,
        _ => {}
    }
}

fn resolve_default_suit_for_card(
    locale: &LocaleContext,
    model: &UserModel,
    card_id: i32,
) -> i32 {
    if model.user_suit_by_suit_id.contains_key(&card_id) {
        return card_id;
    }
    locale
        .masterdata
        .cards
        .get(&card_id)
        .and_then(|c| locale.masterdata.members.get(&c.member_m_id))
        .map(|m| m.init.suit_m_id)
        .unwrap_or(card_id)
}

#[derive(Debug, Default, Deserialize)]
struct LiveSquadWire {
    #[serde(default)]
    card_master_ids: Vec<i32>,
    #[serde(default)]
    user_accessory_ids: Vec<Option<i64>>,
}

#[derive(Debug, Default, Deserialize)]
struct SaveLiveDeckAllRequestWire {
    #[serde(default)]
    deck_id: i32,
    #[serde(default)]
    card_with_suit: KlabDict<i32, i32>,
    #[serde(default)]
    squad_dict: KlabDict<i32, LiveSquadWire>,
}

#[derive(Debug, Default, Deserialize)]
struct SaveLiveDeckCardsRequestWire {
    #[serde(default)]
    deck_id: i32,
    #[serde(default)]
    card_master_ids: KlabDict<i32, i32>,
}

pub fn handle_live_deck_save_all(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: SaveLiveDeckAllRequestWire = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if model.user_status.tutorial_phase == TUTORIAL_PHASE_DECK_EDIT {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_SUIT_CHANGE;
    }

    let deck_id = if req.deck_id > 0 { req.deck_id } else { 1 };
    let mut deck = model
        .user_live_deck_by_id
        .get(&deck_id)
        .cloned()
        .unwrap_or(UserLiveDeck {
            user_live_deck_id: deck_id,
            name: LocalizedText::new(format!("Show Formation {}", deck_id)),
            ..Default::default()
        });

    for (idx, (&card_id, suit_opt)) in req.card_with_suit.iter().enumerate() {
        let pos = idx + 1;
        if pos > 9 {
            break;
        }
        let suit_id = suit_opt
            .copied()
            .unwrap_or_else(|| resolve_default_suit_for_card(locale, &model, card_id));
        set_deck_card_slot(&mut deck, pos, Some(card_id));
        set_deck_suit_slot(&mut deck, pos, Some(suit_id));
    }
    model.user_live_deck_by_id.insert(deck_id, deck);

    for (&party_id, squad_opt) in req.squad_dict.iter() {
        let Some(squad) = squad_opt else {
            continue;
        };
        let c1 = squad.card_master_ids.first().copied();
        let c2 = squad.card_master_ids.get(1).copied();
        let c3 = squad.card_master_ids.get(2).copied();
        let (icon_id, name_key) = locale
            .masterdata
            .get_live_party_info(c1.unwrap_or(0), c2.unwrap_or(0), c3.unwrap_or(0));
        let party = UserLiveParty {
            party_id,
            user_live_deck_id: deck_id,
            name: LocalizedText::new(name_key),
            icon_master_id: icon_id,
            card_master_id_1: c1,
            card_master_id_2: c2,
            card_master_id_3: c3,
            user_accessory_id_1: squad.user_accessory_ids.first().copied().flatten(),
            user_accessory_id_2: squad.user_accessory_ids.get(1).copied().flatten(),
            user_accessory_id_3: squad.user_accessory_ids.get(2).copied().flatten(),
        };
        model.user_live_party_by_id.insert(party_id, party);
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_live_deck_save_cards(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: SaveLiveDeckCardsRequestWire = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if model.user_status.tutorial_phase == TUTORIAL_PHASE_DECK_EDIT {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_SUIT_CHANGE;
    }

    let deck_id = if req.deck_id > 0 { req.deck_id } else { 1 };
    let mut deck = model
        .user_live_deck_by_id
        .get(&deck_id)
        .cloned()
        .unwrap_or(UserLiveDeck {
            user_live_deck_id: deck_id,
            name: LocalizedText::new(format!("Show Formation {}", deck_id)),
            ..Default::default()
        });

    let entries: Vec<(i32, i32)> = req
        .card_master_ids
        .iter()
        .filter_map(|(&pos, cid)| cid.map(|&c| (pos, c)))
        .collect();
    let mut replacements: HashMap<i32, i32> = HashMap::new();

    if entries.len() == 1 {
        let (pos, new_card_id) = entries[0];
        if let Some(old_card) = deck_card_slot(&deck, pos as usize) {
            replacements.insert(old_card, new_card_id);
        }
        let suit_id = resolve_default_suit_for_card(locale, &model, new_card_id);
        set_deck_card_slot(&mut deck, pos as usize, Some(new_card_id));
        set_deck_suit_slot(&mut deck, pos as usize, Some(suit_id));
    } else if entries.len() == 2 {
        let (pos0, card_for_0) = entries[0];
        let (pos1, card_for_1) = entries[1];
        let old0 = deck_card_slot(&deck, pos0 as usize);
        let old1 = deck_card_slot(&deck, pos1 as usize);
        let suit0 = deck_suit_slot(&deck, pos0 as usize);
        let suit1 = deck_suit_slot(&deck, pos1 as usize);
        if let (Some(c0), Some(c1)) = (old0, old1) {
            replacements.insert(c0, card_for_0);
            replacements.insert(c1, card_for_1);
        }
        set_deck_card_slot(&mut deck, pos0 as usize, Some(card_for_0));
        set_deck_suit_slot(&mut deck, pos0 as usize, suit1);
        set_deck_card_slot(&mut deck, pos1 as usize, Some(card_for_1));
        set_deck_suit_slot(&mut deck, pos1 as usize, suit0);
    }

    model.user_live_deck_by_id.insert(deck_id, deck);

    if !replacements.is_empty() {
        for party_opt in model.user_live_party_by_id.map.values_mut() {
            let Some(party) = party_opt.as_mut() else {
                continue;
            };
            if party.user_live_deck_id != deck_id {
                continue;
            }
            let mut touched = false;
            for slot in [
                &mut party.card_master_id_1,
                &mut party.card_master_id_2,
                &mut party.card_master_id_3,
            ] {
                if let Some(cur) = *slot
                    && let Some(&next) = replacements.get(&cur)
                {
                    *slot = Some(next);
                    touched = true;
                }
            }
            if touched {
                let (icon_id, name_key) = locale.masterdata.get_live_party_info(
                    party.card_master_id_1.unwrap_or(0),
                    party.card_master_id_2.unwrap_or(0),
                    party.card_master_id_3.unwrap_or(0),
                );
                party.icon_master_id = icon_id;
                party.name = LocalizedText::new(name_key);
            }
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_live_deck_save_suit(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let deck_id = req.get("deck_id").and_then(Value::as_i64).unwrap_or(1) as i32;
    let card_index = req.get("card_index").and_then(Value::as_i64).unwrap_or(1) as usize;
    let suit_master_id = req
        .get("suit_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let view_status = req
        .get("view_status")
        .and_then(Value::as_i64)
        .unwrap_or(MEMBER_VIEW_STATUS_DEFAULT as i64) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if model.user_status.tutorial_phase == TUTORIAL_PHASE_SUIT_CHANGE {
        model.user_status.tutorial_phase = TUTORIAL_PHASE_GACHA;
    }

    if suit_master_id > 0
        && let Some(deck) = model.user_live_deck_by_id.get_mut(&deck_id)
    {
        set_deck_suit_slot(deck, card_index, Some(suit_master_id));
    }

    if locale
        .masterdata
        .suits
        .get(&suit_master_id)
        .is_some_and(|s| s.member_m_id == MEMBER_MASTER_ID_RINA)
        && let Some(rina) = model.user_member_by_member_id.get_mut(&MEMBER_MASTER_ID_RINA)
    {
        rina.view_status = view_status;
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_live_deck_overwrite(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let src_id = req.get("source_deck_id").and_then(Value::as_i64).unwrap_or(1) as i32;
    let dst_id = req.get("dest_deck_id").and_then(Value::as_i64).unwrap_or(1) as i32;
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if let Some(mut copied) = model.user_live_deck_by_id.get(&src_id).cloned() {
        copied.user_live_deck_id = dst_id;
        model.user_live_deck_by_id.insert(dst_id, copied);
        for offset in 1..=3 {
            let src_party_id = src_id * 100 + offset;
            let dst_party_id = dst_id * 100 + offset;
            if let Some(mut party) = model.user_live_party_by_id.get(&src_party_id).cloned() {
                party.party_id = dst_party_id;
                party.user_live_deck_id = dst_id;
                model.user_live_party_by_id.insert(dst_party_id, party);
            }
        }
        store.save_user_model(user_id, &model, &panels)?;
    }

    Ok(json!({ "user_model": model }))
}

pub fn handle_live_deck_rename(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let deck_id = req.get("deck_id").and_then(Value::as_i64).unwrap_or(1) as i32;
    let deck_name = req.get("deck_name").and_then(Value::as_str).unwrap_or("");
    if locale.serverdata.contains_ng_word(deck_name) {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_COMMON_NG_WORD }),
            1,
        ));
    }
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if let Some(deck) = model.user_live_deck_by_id.get_mut(&deck_id) {
        deck.name = LocalizedText::new(deck_name);
        store.save_user_model(user_id, &model, &panels)?;
    }
    Ok((json!({ "user_model": model }), 0))
}

fn present_item_to_json(p: &idolfestive_userdata::UserPresentItem) -> Value {
    json!({
        "id": p.present_id as i32,
        "content": {
            "content_type": p.content_type,
            "content_id": p.content_id,
            "content_amount": p.content_amount
        },
        "present_route_type": PRESENT_ROUTE_TYPE_ADMIN_PRESENT,
        "present_route_id": null,
        "param_server": { "dot_under_text": p.title },
        "param_client": null,
        "posted_at": p.created_at,
        "expired_at": if p.expired_at > 0 { json!(p.expired_at) } else { Value::Null },
        "is_new": false
    })
}

fn present_history_item_to_json(h: &idolfestive_userdata::UserPresentHistoryItem) -> Value {
    json!({
        "content": {
            "content_type": h.content_type,
            "content_id": h.content_id,
            "content_amount": h.content_amount
        },
        "present_route_type": h.present_route_type,
        "present_route_id": h.present_route_id,
        "param_server": { "dot_under_text": h.title },
        "param_client": h.param_client,
        "history_created_at": h.history_created_at
    })
}

pub fn handle_present_fetch(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let presents = store.list_presents(user_id)?;
    let list: Vec<Value> = presents.iter().map(present_item_to_json).collect();
    let history = store.list_present_history(user_id, 200)?;
    let history_json: Vec<Value> = history.iter().map(present_history_item_to_json).collect();
    Ok(json!({
        "present_items": list,
        "present_history_items": history_json,
        "present_count": presents.len() as i32
    }))
}

pub fn handle_present_receive(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    // Match Go ReceivePresentRequest: client sends `{ "ids": [...] }`.
    let ids: Vec<i64> = req
        .get("ids")
        .or_else(|| req.get("present_ids"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let claimed = store.remove_presents(user_id, &ids)?;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let mut received_contents = Vec::with_capacity(claimed.len());
    let mut card_grade_up_result: Vec<Value> = Vec::new();
    for p in &claimed {
        let content = Content {
            content_type: p.content_type,
            content_id: p.content_id,
            content_amount: p.content_amount,
        };
        if p.content_type == CONTENT_TYPE_CARD {
            let existing = model.user_card_by_card_id.get(&p.content_id).cloned();
            let is_max_duplicate = existing.as_ref().is_some_and(|c| c.grade >= CARD_MAX_GRADE);
            let before_grade = existing.as_ref().map(|c| c.grade).unwrap_or(0);
            grant_content(store, locale, user_id, &mut model, content)?;
            let after = model.user_card_by_card_id.get(&p.content_id);
            let after_grade = if is_max_duplicate {
                CARD_MAX_GRADE
            } else {
                after.map(|c| c.grade).unwrap_or(0)
            };
            let level = after.map(|c| c.level).unwrap_or(1);
            let converted_content = if is_max_duplicate {
                Some(card_radiance_reward(locale, p.content_id))
            } else {
                None
            };
            let (before_love_level_limit, after_love_level_limit) = if let Some(card_meta) =
                locale.masterdata.cards.get(&p.content_id)
            {
                if is_max_duplicate {
                    let lvl = model
                        .user_member_by_member_id
                        .get(&card_meta.member_m_id)
                        .map(|m| love_level_from_love_point(locale, m.love_point_limit))
                        .unwrap_or(1);
                    (lvl, lvl)
                } else {
                    let plus_level = locale
                        .masterdata
                        .card_rarities
                        .get(&card_meta.card_rarity_type)
                        .map(|r| r.plus_level)
                        .unwrap_or(1);
                    increase_member_love_level_limit(
                        locale,
                        &mut model,
                        card_meta.member_m_id,
                        plus_level,
                    )
                }
            } else {
                (1, 1)
            };
            if existing.is_some() {
                card_grade_up_result.push(json!({
                    "card_master_id": p.content_id,
                    "level": level,
                    "before_grade": before_grade,
                    "after_grade": after_grade,
                    "content": converted_content,
                    "limit_exceeded": false,
                    "before_love_level_limit": before_love_level_limit,
                    "after_love_level_limit": after_love_level_limit
                }));
            }
        } else {
            grant_content(store, locale, user_id, &mut model, content)?;
        }
        received_contents.push(content);
    }
    store.save_user_model(user_id, &model, &panels)?;
    store.record_present_history(user_id, &claimed, PRESENT_ROUTE_TYPE_ADMIN_PRESENT)?;
    let remaining = store.list_presents(user_id)?;
    let remaining_json: Vec<Value> = remaining.iter().map(present_item_to_json).collect();
    let history = store.list_present_history(user_id, 200)?;
    let history_json: Vec<Value> = history.iter().map(present_history_item_to_json).collect();
    Ok(json!({
        "user_model_diff": model,
        "present_items": remaining_json,
        "present_history_items": history_json,
        "received_present_items": received_contents,
        "limit_exceeded_items": [],
        "card_grade_up_result": card_grade_up_result,
        "present_count": remaining.len() as i32
    }))
}

pub fn handle_trade_fetch(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
) -> Result<Value> {
    let mut trades: Vec<Value> = locale
        .serverdata
        .trades
        .values()
        .map(|t| t.raw_json.clone())
        .collect();
    crate::events::append_active_event_trades(store, locale, user_id, &mut trades)?;
    crate::events::inject_subscription_pass_trades(locale, cfg, &mut trades);
    Ok(json!({
        "trades": trades
    }))
}

pub fn handle_save_unlocked_scene(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let scene_types: Vec<i32> = req
        .get("unlock_scene_types")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_i64).map(|v| v as i32).collect())
        .unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    for st in scene_types {
        let already_opened = model
            .user_unlock_scenes_by_enum
            .get(&st)
            .is_some_and(|u| u.status >= UNLOCK_SCENE_STATUS_OPENED);
        if !already_opened {
            model.user_unlock_scenes_by_enum.insert(
                st,
                UserUnlockScene {
                    unlock_scene_type: st,
                    status: UNLOCK_SCENE_STATUS_OPENED,
                },
            );
        }
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_save_scene_tips(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if let Some(tip) = req.get("scene_tips_type").and_then(Value::as_i64) {
        let tip_id = tip as i32;
        model
            .user_scene_tips_by_enum
            .insert(tip_id, UserSceneTips { scene_tips_type: tip_id });
        store.save_user_model(user_id, &model, &panels)?;
    }
    Ok(json!({ "user_model": model }))
}

pub fn handle_save_rule_description(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let ids: Vec<i32> = req
        .get("rule_description_master_ids")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_i64).map(|v| v as i32).collect())
        .unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    for id in ids {
        model.user_rule_description_by_id.insert(
            id,
            UserRuleDescription {
                display_status: RULE_DESCRIPTION_DISPLAY_STATUS_DISPLAY,
            },
        );
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_save_reference_book(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if let Some(id) = req.get("reference_book_id").and_then(Value::as_i64) {
        let book_id = id as i32;
        model.user_reference_book_by_id.insert(
            book_id,
            UserReferenceBook {
                reference_book_id: book_id,
            },
        );
        store.save_user_model(user_id, &model, &panels)?;
    }
    Ok(json!({ "user_model": model }))
}

pub fn handle_fetch_shop_top(cfg: &RuntimeConfig) -> Value {
    let shop_open = |is_open: bool| {
        json!([{
            "shop_event_item_exchange_type": null,
            "is_open": is_open
        }])
    };
    let subscription_products: Vec<Value> = crate::billing::build_private_billing_catalog(cfg)
        .into_iter()
        .filter(|o| o.billing_product_type == BILLING_PRODUCT_TYPE_SUBSCRIPTION)
        .map(|o| o.to_shop_billing_product_json())
        .collect();
    // ShopTopVO indexes all 5 standard shop types on open; missing keys throw KeyNotFoundException.
    // Supplying the subscription product populates the All Stars Pass card thumbnail on Shop Top.
    json!({
        "shop_event_badge": [],
        "banners": [],
        "user_info_trigger": crate::account::empty_user_info_trigger_json(),
        "is_open_by_shop_type": [
            SHOP_TYPE_BILLING_PACK, shop_open(true),
            SHOP_TYPE_BILLING_NORMAL, shop_open(true),
            SHOP_TYPE_EVENT_EXCHANGE, shop_open(false),
            SHOP_TYPE_ITEM_EXCHANGE, shop_open(false),
            SHOP_TYPE_BILLING_SUBSCRIPTION, shop_open(true)
        ],
        "product_list": subscription_products,
        "is_sns_coin_sale": false
    })
}

pub fn handle_fetch_profile(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let requested_uid = req
        .get("user_id")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .filter(|&id| id > 0)
        .unwrap_or(user_id);

    let (target_uid, mut model, panels) = match store.load_user_model(requested_uid)? {
        Some((m, p)) => (requested_uid, m, p),
        None => {
            let (m, p) = store.load_user_model(user_id)?.context("user not found")?;
            (user_id, m, p)
        }
    };

    let repaired_limits = repair_member_love_point_limits(locale, &mut model);
    let repaired_bonds = sync_member_bond_unlocks(store, locale, target_uid, &mut model);
    if repaired_limits || repaired_bonds {
        store.save_user_model(target_uid, &model, &panels)?;
    }

    let st = &model.user_status;
    let rec_card = model
        .user_card_by_card_id
        .get(&st.recommend_card_master_id);

    let mut owned_card_count: HashMap<i32, i32> = HashMap::new();
    let mut all_training_activated_card_count: HashMap<i32, i32> = HashMap::new();
    for card in model.user_card_by_card_id.map.values().flatten() {
        if let Some(meta) = locale.masterdata.cards.get(&card.card_master_id) {
            *owned_card_count.entry(meta.member_m_id).or_insert(0) += 1;
            if card.is_all_training_activated {
                *all_training_activated_card_count
                    .entry(meta.member_m_id)
                    .or_insert(0) += 1;
            }
        }
    }

    let mut member_ids: Vec<i32> = locale.masterdata.members.keys().copied().collect();
    for &mid in model.user_member_by_member_id.map.keys() {
        if !member_ids.contains(&mid) {
            member_ids.push(mid);
        }
    }
    member_ids.sort_unstable();

    let mut total_love = 0i32;
    let mut love_members = Vec::with_capacity(member_ids.len());
    let mut user_members = Vec::with_capacity(member_ids.len());
    for mid in member_ids {
        let (love_point, love_level, love_point_limit) =
            if let Some(m) = model.user_member_by_member_id.get(&mid) {
                (m.love_point, m.love_level, m.love_point_limit)
            } else if let Some(meta) = locale.masterdata.members.get(&mid) {
                (
                    meta.init.love_point,
                    meta.init.love_level,
                    meta.init.love_point_limit,
                )
            } else {
                (0, 1, 0)
            };
        total_love = total_love.saturating_add(love_point);
        love_members.push(json!({
            "member_master_id": mid,
            "love_point": love_point
        }));
        user_members.push(json!({
            "member_master_id": mid,
            "love_level": love_level,
            "love_point_limit": love_point_limit,
            "owned_card_count": owned_card_count.get(&mid).copied().unwrap_or(0),
            "all_training_activated_card_count": all_training_activated_card_count.get(&mid).copied().unwrap_or(0)
        }));
    }

    let mut live_play_by_type: HashMap<i32, i32> = HashMap::new();
    let mut live_clear_by_type: HashMap<i32, i32> = HashMap::new();
    for ld in model.user_live_difficulty_by_difficulty_id.map.values().flatten() {
        if ld.clear_count > 0
            && let Some(meta) = locale.masterdata.live_difficulties.get(&ld.live_difficulty_id)
        {
            *live_play_by_type
                .entry(meta.live_difficulty_type)
                .or_insert(0) += ld.clear_count;
            *live_clear_by_type
                .entry(meta.live_difficulty_type)
                .or_insert(0) += 1;
        }
    }
    let mut live_play_count: KlabDict<i32, i32> = KlabDict::new();
    let mut live_clear_count: KlabDict<i32, i32> = KlabDict::new();
    for diff_type in [
        LIVE_DIFFICULTY_TYPE_NORMAL,
        LIVE_DIFFICULTY_TYPE_HARD,
        LIVE_DIFFICULTY_TYPE_EXPERT,
        LIVE_DIFFICULTY_TYPE_EXPERT_PLUS,
        LIVE_DIFFICULTY_TYPE_EXPERT_PLUS_PLUS,
    ] {
        live_play_count.insert(
            diff_type,
            live_play_by_type.get(&diff_type).copied().unwrap_or(0),
        );
        live_clear_count.insert(
            diff_type,
            live_clear_by_type.get(&diff_type).copied().unwrap_or(0),
        );
    }

    let live_partner_cards: Vec<Value> = (1..=7)
        .map(|category| {
            json!({
                "live_partner_category_master_id": category,
                "partner_card": {
                    "card_master_id": 0,
                    "level": 0,
                    "grade": 0,
                    "love_level": 0,
                    "is_awakening": false,
                    "is_awakening_image": false,
                    "is_all_training_activated": false,
                    "active_skill_level": 0,
                    "passive_skill_levels": [],
                    "additional_passive_skill_ids": [],
                    "max_free_passive_skill": 0,
                    "training_stamina": 0,
                    "training_appeal": 0,
                    "training_technique": 0,
                    "member_love_panels": []
                }
            })
        })
        .collect();

    let custom_profile = model.user_set_profile_by_id.get(&1);
    let (max_score_diff_id, max_score_val) = if let Some(cp) = custom_profile
        && cp.voltage_live_difficulty_id > 0
    {
        let score = model
            .user_live_difficulty_by_difficulty_id
            .get(&cp.voltage_live_difficulty_id)
            .map(|d| d.max_score)
            .unwrap_or(0);
        (Some(cp.voltage_live_difficulty_id), score)
    } else {
        (st.max_score_live_difficulty_master_id, st.live_max_score)
    };
    let (max_combo_diff_id, max_combo_val) = if let Some(cp) = custom_profile
        && cp.commbo_live_difficulty_id > 0
    {
        let combo = model
            .user_live_difficulty_by_difficulty_id
            .get(&cp.commbo_live_difficulty_id)
            .map(|d| d.max_combo)
            .unwrap_or(0);
        (Some(cp.commbo_live_difficulty_id), combo)
    } else {
        (st.max_combo_live_difficulty_master_id, st.live_max_combo)
    };

    Ok(json!({
        "profile_info": {
            "basic_info": {
                "user_id": target_uid,
                "name": st.name,
                "rank": st.rank,
                "last_played_at": st.last_login_at,
                "recommend_card_master_id": st.recommend_card_master_id,
                "recommend_card_level": rec_card.map(|c| c.level).unwrap_or(1),
                "is_recommend_card_image_awaken": rec_card.map(|c| c.is_awakening_image).unwrap_or(false),
                "is_recommend_card_all_training_activated": rec_card.map(|c| c.is_all_training_activated).unwrap_or(false),
                "emblem_id": st.emblem_id,
                "is_new": false,
                "introduction_message": st.message,
                "friend_approved_at": null,
                "request_status": FRIEND_REQUEST_STATUS_NONE,
                "is_request_pending": false
            },
            "total_love_point": total_love,
            "love_members": love_members,
            "member_guild_member_master_id": st.member_guild_member_master_id
        },
        "guest_info": {
            "live_partner_cards": live_partner_cards
        },
        "play_info": {
            "live_play_count": live_play_count,
            "live_clear_count": live_clear_count,
            "joined_live_card_ranking": [],
            "play_skill_card_ranking": [],
            "max_score_live_difficulty": {
                "live_difficulty_master_id": max_score_diff_id,
                "score": max_score_val
            },
            "max_combo_live_difficulty": {
                "live_difficulty_master_id": max_combo_diff_id,
                "score": max_combo_val
            }
        },
        "member_info": {
            "user_members": user_members
        }
    }))
}

pub fn handle_trade_execute(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let mut items: Vec<(i32, i32)> = Vec::new();
    if let Some(arr) = req
        .get("trade_products")
        .or_else(|| req.get("products"))
        .and_then(Value::as_array)
    {
        for entry in arr {
            let pid = entry
                .get("product_id")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let cnt = entry
                .get("trade_count")
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .max(1) as i32;
            if pid > 0 {
                items.push((pid, cnt));
            }
        }
    }
    if items.is_empty() {
        let product_id = req
            .get("product_id")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        let trade_count = req
            .get("trade_count")
            .and_then(Value::as_i64)
            .unwrap_or(1)
            .max(1) as i32;
        if product_id > 0 {
            items.push((product_id, trade_count));
        }
    }

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let mut is_send_present_box = false;
    for (product_id, trade_count) in items {
        if let Some(in_box) = crate::events::try_execute_subscription_pass_trade(
            store,
            locale,
            cfg,
            user_id,
            &mut model,
            product_id,
            trade_count,
        )? {
            is_send_present_box |= in_box;
        } else if let Some(in_box) = crate::events::try_execute_active_event_trade(
            store,
            locale,
            cfg,
            user_id,
            &mut model,
            product_id,
            trade_count,
        )? {
            is_send_present_box |= in_box;
        } else if let Some(prod) = locale.serverdata.trade_products.get(&product_id) {
            for c in &prod.contents {
                grant_content(
                    store,
                    locale,
                    user_id,
                    &mut model,
                    Content {
                        content_type: c.content_type,
                        content_id: c.content_id,
                        content_amount: c.content_amount.saturating_mul(trade_count),
                    },
                )?;
            }
        }
    }
    store.save_user_model(user_id, &model, &panels)?;
    let mut trades: Vec<Value> = locale
        .serverdata
        .trades
        .values()
        .map(|t| t.raw_json.clone())
        .collect();
    crate::events::append_active_event_trades(store, locale, user_id, &mut trades)?;
    crate::events::inject_subscription_pass_trades(locale, cfg, &mut trades);
    Ok(json!({
        "trades": trades,
        "is_send_present_box": is_send_present_box,
        "user_model_diff": model
    }))
}

pub fn handle_card_flag_update(
    store: &UserDataStore,
    user_id: i32,
    path: &str,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let card_id = req
        .get("card_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    match path {
        "/card/changeFavorite" => {
            if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
                card.is_favorite = req
                    .get("is_favorite")
                    .and_then(Value::as_bool)
                    .unwrap_or(!card.is_favorite);
            }
        }
        "/card/changeIsAwakeningImage" => {
            if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
                card.is_awakening_image = req
                    .get("is_awakening_image")
                    .and_then(Value::as_bool)
                    .unwrap_or(!card.is_awakening_image);
            }
        }
        "/card/updateCardNewFlag" => {
            if let Some(ids) = req.get("card_master_ids").and_then(Value::as_array) {
                for id in ids.iter().filter_map(Value::as_i64) {
                    if let Some(card) = model.user_card_by_card_id.get_mut(&(id as i32)) {
                        card.is_new = false;
                    }
                }
            } else if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
                card.is_new = false;
            }
        }
        _ => {}
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model_diff": model }))
}

/// Marks a Main Story cell cleared (`user_story_main_by_story_main_id`) so the client clears
/// the NEW badge and unlocks the following Stage or Episode cell, records optional member choice,
/// updates `is_auto_mode`, and awards 10 Star Gems on first clear.
pub fn handle_finish_user_story_main(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let cell_id = req.get("cell_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let is_auto_mode = req.get("is_auto_mode").and_then(Value::as_bool);
    let member_id = req
        .get("member_id")
        .and_then(Value::as_i64)
        .map(|v| v as i32);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if let Some(auto) = is_auto_mode {
        model.user_status.is_auto_mode = auto;
    }

    let mut first_clear_reward: Vec<Value> = Vec::new();
    if cell_id > 0 {
        let is_first_clear = !model.user_story_main_by_story_main_id.contains_key(&cell_id);
        model.user_story_main_by_story_main_id.insert(
            cell_id,
            UserStoryMain {
                story_main_master_id: cell_id,
            },
        );
        if is_first_clear {
            let reward = Content {
                content_type: CONTENT_TYPE_SNS_COIN,
                content_id: 0,
                content_amount: 10,
            };
            let _ = store.add_present(user_id, reward.clone(), "Main Story Clear Reward", 90);
            first_clear_reward.push(json!({
                "content_type": reward.content_type,
                "content_id": reward.content_id,
                "content_amount": reward.content_amount,
            }));
        }
        if let Some(mid) = member_id {
            model
                .user_story_main_selected_by_story_main_cell_id
                .insert(
                    cell_id,
                    json!({
                        "story_main_cell_id": cell_id,
                        "selected_id": mid,
                    }),
                );
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({
        "user_model_diff": model,
        "first_clear_reward": first_clear_reward,
    }))
}

pub fn handle_finish_story_linkage(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let cell_id = req.get("cell_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let is_auto_mode = req.get("is_auto_mode").and_then(Value::as_bool);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if let Some(auto) = is_auto_mode {
        model.user_status.is_auto_mode = auto;
    }
    if cell_id > 0 {
        model.user_story_linkage_by_id.insert(
            cell_id,
            json!({ "story_linkage_cell_master_id": cell_id }),
        );
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({
        "user_model_diff": model,
        "has_additional_rewards": false,
    }))
}

pub fn handle_save_browse_story_main_digest_movie(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let part_id = req.get("part_id").and_then(Value::as_i64).unwrap_or(0) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if part_id > 0 {
        model.user_story_main_part_digest_movie_by_id.insert(
            part_id,
            json!({ "story_main_part_master_id": part_id }),
        );
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_finish_user_story_side(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let story_id = req
        .get("story_side_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let is_auto_mode = req.get("is_auto_mode").and_then(Value::as_bool);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if let Some(auto) = is_auto_mode {
        model.user_status.is_auto_mode = auto;
    }
    if story_id > 0 {
        let now = Utc::now().timestamp();
        let mut entry = model
            .user_story_side_by_id
            .get(&story_id)
            .cloned()
            .unwrap_or(UserStorySide {
                story_side_master_id: story_id,
                is_new: false,
                acquired_at: now,
            });
        entry.is_new = false;
        model.user_story_side_by_id.insert(story_id, entry);
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_finish_user_story_member(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let story_id = req
        .get("story_member_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let is_auto_mode = req.get("is_auto_mode").and_then(Value::as_bool);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if let Some(auto) = is_auto_mode {
        model.user_status.is_auto_mode = auto;
    }
    if story_id > 0 {
        let now = Utc::now().timestamp();
        let mut entry = model
            .user_story_member_by_id
            .get(&story_id)
            .cloned()
            .unwrap_or(UserStoryMember {
                story_member_master_id: story_id,
                is_new: true,
                acquired_at: now,
            });
        let story_meta = locale.masterdata.story_members.get(&story_id);
        if entry.is_new {
            entry.is_new = false;
            if let Some(meta) = story_meta
                && !meta.rewards.is_empty()
            {
                for r in &meta.rewards {
                    let _ = deliver_reward_or_present(
                        store,
                        locale,
                        user_id,
                        &mut model,
                        Content {
                            content_type: r.content_type,
                            content_id: r.content_id,
                            content_amount: r.content_amount.max(1),
                        },
                        "Bond Episode Clear Reward",
                        90,
                    );
                }
                let trigger_id = next_trigger_id();
                model.user_info_trigger_basic_by_trigger_id.insert(
                    trigger_id,
                    json!({
                        "trigger_id": trigger_id,
                        "info_trigger_type": INFO_TRIGGER_TYPE_STORY_MEMBER_REWARD,
                        "param_int": story_id
                    }),
                );
            }
        }
        if let Some(unlock_live_id) = story_meta.and_then(|m| m.unlock_live_id)
            && let Some(live) = locale.masterdata.lives.get(&unlock_live_id)
        {
            for &did in &live.difficulty_ids {
                if !model.user_live_difficulty_by_difficulty_id.contains_key(&did) {
                    model.user_live_difficulty_by_difficulty_id.insert(
                        did,
                        UserLiveDifficulty {
                            live_difficulty_id: did,
                            is_new: true,
                            ..Default::default()
                        },
                    );
                }
            }
        }
        model.user_story_member_by_id.insert(story_id, entry);
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_story_event_history_unlock(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let event_story_id = req
        .get("event_story_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if event_story_id > 0 {
        let newly_unlocked = !model
            .user_story_event_history_by_id
            .contains_key(&event_story_id);
        model.user_story_event_history_by_id.insert(
            event_story_id,
            UserStoryEventHistory {
                story_event_id: event_story_id,
            },
        );
        if newly_unlocked
            && cfg.resource_config().consume_misc_items
            && let Some(&(unlock_item_id, cost_amount, _)) =
                locale.masterdata.story_event_details.get(&event_story_id)
            && cost_amount > 0
        {
            let owned = model
                .user_story_event_unlock_item_by_id
                .get(&unlock_item_id)
                .map(|i| i.amount)
                .unwrap_or(0);
            let spend = cost_amount.min(owned.max(0));
            if spend > 0 {
                let next_amt = store.add_content(
                    user_id,
                    Content {
                        content_type: CONTENT_TYPE_STORY_EVENT_UNLOCK,
                        content_id: unlock_item_id,
                        content_amount: -spend,
                    },
                )?;
                sync_content_into_model(
                    &mut model,
                    CONTENT_TYPE_STORY_EVENT_UNLOCK,
                    unlock_item_id,
                    next_amt,
                );
            }
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

pub fn handle_story_event_history_finish(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let is_auto_mode = req.get("is_auto_mode").and_then(Value::as_bool);

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    if let Some(auto) = is_auto_mode {
        model.user_status.is_auto_mode = auto;
        store.save_user_model(user_id, &model, &panels)?;
    }

    Ok(json!({ "user_model": model }))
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

    fn make_tutorial_store(locale: &LocaleContext) -> (UserDataStore, i32) {
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory sqlite");
        let mut cfg = RuntimeConfig::default();
        cfg.tutorial = true;
        let (uid, _auth) = store
            .create_new_account(locale, &cfg, Some(605_593_146), "")
            .expect("create account");
        (store, uid)
    }

    #[test]
    fn set_profile_birthday_and_tutorial_flow_match_go_wire_format() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let (store, uid) = make_tutorial_store(&locale);
        let cfg = RuntimeConfig::default();

        let (prof_body, prof_rtype) = handle_set_profile(
            &store,
            &locale,
            uid,
            r#"{"name":"mizu","nickname":"mizumo"}"#,
        )
        .expect("setProfile");
        assert_eq!(prof_rtype, 0);
        assert_eq!(
            prof_body["user_model"]["user_status"]["name"]["dot_under_text"],
            "mizu"
        );
        assert_eq!(
            prof_body["user_model"]["user_status"]["nickname"]["dot_under_text"],
            "mizumo"
        );

        let (bday_body, bday_rtype) =
            handle_set_profile_birthday(&store, uid, r#"{"month":6,"day":9}"#).expect("birthday");
        assert_eq!(bday_rtype, 0);
        let um = bday_body
            .get("user_model")
            .expect("setProfileBirthday must return user_model");
        assert!(bday_body.get("user_model_diff").is_none());
        assert_eq!(um["user_status"]["birth_month"], 6);
        assert_eq!(um["user_status"]["birth_day"], 9);
        assert_eq!(
            um["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_CORE_PLAYABLE
        );

        let core_body = handle_tutorial_core_playable_end(&store, uid).expect("core playable end");
        assert_eq!(
            core_body["user_model"]["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_TIMING_ADJUSTER
        );

        let timing_body =
            handle_tutorial_timing_adjuster_end(&store, uid).expect("timing adjuster end");
        assert_eq!(
            timing_body["user_model"]["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_FAVORIATE_MEMBER
        );

        let fav_body =
            handle_set_favorite_member(&store, &locale, uid, r#"{"member_master_id":1}"#)
                .expect("setFavoriteMember");
        assert_eq!(
            fav_body["user_model"]["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_LOVE_POINT_UP
        );
        assert_eq!(
            fav_body["user_model"]["user_status"]["recommend_card_master_id"],
            100_012_001
        );

        let tap_body =
            handle_navi_tap_love_point(&store, &locale, &cfg, uid, r#"{"member_master_id":1}"#)
                .expect("tapLovePoint");
        assert_eq!(
            tap_body["user_model"]["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_TRAINING_LEVEL_UP
        );

        let lv_body = handle_level_up_card(
            &store,
            &locale,
            &cfg,
            uid,
            r#"{"card_master_id":100012001,"additional_level":1}"#,
        )
        .expect("levelUpCard");
        assert_eq!(
            lv_body["user_model_diff"]["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_TRAINING_ACTIVATE_CELL
        );

        let cell_body = handle_activate_training_tree_cell(
            &store,
            &locale,
            &cfg,
            uid,
            r#"{"card_master_id":100012001,"cell_master_ids":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17]}"#,
        )
        .expect("activateTrainingTreeCell");
        assert_eq!(
            cell_body["user_model_diff"]["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_DECK_EDIT
        );
        let fetched_tree =
            handle_fetch_training_tree(&store, uid, r#"{"card_master_id":100012001}"#)
                .expect("fetchTrainingTree");
        assert_eq!(
            fetched_tree["user_card_training_tree_cell_list"]
                .as_array()
                .unwrap()
                .len(),
            17
        );

        let save_all_payload = r#"{
            "deck_id": 1,
            "card_with_suit": [
                100012001, null,
                100021001, 100021001,
                100031001, 100031001,
                100041001, 100041001,
                100051001, 100051001,
                100061001, 100061001,
                100071001, 100071001,
                100081001, 100081001,
                100091001, 100091001
            ],
            "squad_dict": [
                101, {"card_master_ids":[100012001,100021001,100031001],"user_accessory_ids":[null,null,null]},
                102, {"card_master_ids":[100041001,100051001,100061001],"user_accessory_ids":[null,null,null]},
                103, {"card_master_ids":[100071001,100081001,100091001],"user_accessory_ids":[null,null,null]}
            ]
        }"#;
        let deck_body =
            handle_live_deck_save_all(&store, &locale, uid, save_all_payload).expect("saveDeckAll");
        assert_eq!(
            deck_body["user_model"]["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_SUIT_CHANGE
        );
        let (persisted_after_deck, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(
            persisted_after_deck.user_live_deck_by_id.get(&1).unwrap().card_master_id_1,
            Some(100_012_001)
        );
        assert_eq!(
            persisted_after_deck.user_live_party_by_id.get(&101).unwrap().card_master_id_1,
            Some(100_012_001)
        );

        let suit_body = handle_live_deck_save_suit(
            &store,
            &locale,
            uid,
            r#"{"deck_id":1,"card_index":1,"suit_master_id":100012001,"view_status":1}"#,
        )
        .expect("saveSuit");
        assert_eq!(
            suit_body["user_model"]["user_status"]["tutorial_phase"],
            TUTORIAL_PHASE_GACHA
        );
        let (persisted_after_suit, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(
            persisted_after_suit.user_live_deck_by_id.get(&1).unwrap().suit_master_id_1,
            Some(100_012_001)
        );

        // Verify login self-heal reverts broken SUIT_CHANGE accounts whose SR is absent from Deck 1.
        let (mut broken_model, _) = store.load_user_model(uid).unwrap().unwrap();
        broken_model.user_status.tutorial_phase = TUTORIAL_PHASE_SUIT_CHANGE;
        broken_model.user_status.recommend_card_master_id = 100_062_001;
        broken_model.user_card_by_card_id.insert(
            100_062_001,
            UserCard {
                card_master_id: 100_062_001,
                training_activated_cell_count: 5,
                ..Default::default()
            },
        );
        crate::account::repair_tutorial_deck_and_suit_state(&locale, &mut broken_model);
        assert_eq!(
            broken_model.user_status.tutorial_phase,
            TUTORIAL_PHASE_DECK_EDIT
        );
    }

    #[test]
    fn set_profile_birthday_rejects_invalid_month_or_day() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let (store, uid) = make_tutorial_store(&locale);
        let (bad_month, rtype) =
            handle_set_profile_birthday(&store, uid, r#"{"month":13,"day":9}"#).unwrap();
        assert_eq!(rtype, 1);
        assert_eq!(
            bad_month["recoverable_exception_type"],
            RECOVERABLE_EXCEPTION_TYPE_BIRTHDAY_VALIDATE_ERROR_MONTH
        );

        let (bad_day, rtype) =
            handle_set_profile_birthday(&store, uid, r#"{"month":6,"day":0}"#).unwrap();
        assert_eq!(rtype, 1);
        assert_eq!(
            bad_day["recoverable_exception_type"],
            RECOVERABLE_EXCEPTION_TYPE_BIRTHDAY_VALIDATE_ERROR_DAY
        );
    }

    #[test]
    fn live_start_and_finish_tutorial_match_go_wire_schema_with_real_stage() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let Ok(paths) = ResolvedPaths::resolve(&root, None, DataSourceMode::Auto) else {
            return;
        };
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let (store, uid) = make_tutorial_store(&locale);
        let cfg = RuntimeConfig::default();
        let stages_dir = paths
            .stages_dir
            .as_ref()
            .map(|r| r.canonical_path.as_path());
        assert!(
            stages_dir.is_some(),
            "expected resolved stages_dir from assets/stages"
        );

        let start_payload = r#"{"live_difficulty_id":60000001,"deck_id":1,"partner_user_id":0,"partner_card_master_id":0,"lp_magnification":0,"is_auto_play":false,"is_reference_book":false}"#;
        let start =
            handle_live_start(&store, &locale, &cfg, stages_dir, uid, start_payload).unwrap();
        let live = start.get("live").expect("live object");
        assert_eq!(live["live_type"], LIVE_TYPE_MANUAL);
        assert_eq!(live["deck_id"], 1);
        assert_eq!(live["is_partner_friend"], true);
        assert!(live.get("live_partner_card").is_some());
        assert!(live.get("cell_id").is_some());
        assert!(live.get("tower_live").is_none());
        let notes = live["live_stage"]["live_notes"]
            .as_array()
            .expect("live_notes array");
        assert!(
            !notes.is_empty(),
            "tutorial stage 60000001 must load real notes"
        );

        let finish_payload = r#"{"live_score":{"current_score":12345,"max_combo":10,"remaining_stamina":5000},"live_finish_status":1}"#;
        let finish = handle_live_finish(&store, &locale, &cfg, uid, true, finish_payload).unwrap();
        let lr = finish.get("live_result").expect("live_result");
        for key in [
            "live_difficulty_master_id",
            "live_deck_id",
            "standard_drops",
            "additional_drops",
            "gimmick_drops",
            "member_love_statuses",
            "mvp",
            "partner",
            "live_result_achievements",
            "live_result_achievement_status",
            "voltage",
            "last_best_voltage",
            "before_user_exp",
            "gain_user_exp",
            "is_reward_accessory_in_present_box",
            "active_event_result",
            "live_result_tower",
            "live_result_member_guild",
            "live_finish_status",
        ] {
            assert!(lr.get(key).is_some(), "missing LiveResult key {}", key);
        }
        assert_eq!(lr["live_difficulty_master_id"], 60_000_001);
        assert_eq!(lr["voltage"], 12_345);
    }

    #[test]
    fn fetch_bootstrap_and_home_responses_match_go_wire_schema() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let (store, uid) = make_tutorial_store(&locale);
        let req = r#"{"bootstrap_fetch_types":[2,3,4,9],"device_token":""}"#;
        let cfg = RuntimeConfig::default();
        let resp = crate::account::handle_fetch_bootstrap(&store, &locale, &cfg, uid, req).unwrap();

        let billing = &resp["billing_state_info"];
        assert!(billing.get("age").is_some());
        assert_eq!(billing["current_month_purchase_price"], 0);

        let trigger = &resp["user_info_trigger"];
        for k in [
            "user_info_trigger_gacha_point_exchange_rows",
            "user_info_trigger_expired_gift_box_rows",
            "user_info_trigger_event_marathon_show_result_rows",
            "user_info_trigger_event_mining_show_result_rows",
            "user_info_trigger_event_coop_show_result_rows",
            "user_info_trigger_subscription_trial_end_rows",
            "user_info_trigger_subscription_end_rows",
            "user_info_trigger_member_guild_ranking_show_result_rows",
        ] {
            assert!(trigger.get(k).is_some(), "missing UserInfoTrigger key {}", k);
        }

        assert!(resp["fetch_bootstrap_banner_response"].get("banners").is_some());
        assert!(
            resp["fetch_bootstrap_subscription_response"]
                .get("continue_rewards")
                .is_some()
        );
        let badge = &resp["fetch_bootstrap_new_badge_response"];
        for k in [
            "is_new_main_story",
            "unreceived_present_box",
            "is_unreceived_present_box_subscription",
            "notice_new_arrivals_ids",
            "is_update_friend",
            "unreceived_mission",
            "unreceived_challenge_beginner",
            "daily_theater_today_id",
        ] {
            assert!(badge.get(k).is_some(), "missing BootstrapNewBadge key {}", k);
        }
        let login_bonus = &resp["fetch_bootstrap_login_bonus_response"];
        assert!(login_bonus.get("next_login_bons_receive_at").is_some());

        // Corrupt one member's love_point_limit (simulating the pre-fix gradeUp bug: 4930 + 16 = 4946)
        // and confirm fetchProfile auto-repairs it to an exact m_member_love_level threshold.
        {
            let (mut model, panels) = store.load_user_model(uid).unwrap().unwrap();
            model.user_member_by_member_id.get_mut(&2).unwrap().love_point_limit = 4946;
            store.save_user_model(uid, &model, &panels).unwrap();
        }
        let profile = handle_fetch_profile(&store, &locale, uid, "{}").unwrap();
        assert!(profile.get("profile_info").is_some());
        assert!(profile.get("guest_info").is_some());
        assert!(profile.get("play_info").is_some());
        assert!(profile.get("member_info").is_some());
        let repaired_members = profile["member_info"]["user_members"].as_array().unwrap();
        assert_eq!(repaired_members.len(), 30);
        let valid_thresholds = &locale.masterdata.member_love_levels[1..];
        for m in repaired_members {
            let lim = m["love_point_limit"].as_i64().unwrap() as i32;
            assert!(
                valid_thresholds.contains(&lim),
                "love_point_limit {} must match an exact m_member_love_level threshold",
                lim
            );
        }

        let shop_top = handle_fetch_shop_top(&cfg);
        let is_open_arr = shop_top["is_open_by_shop_type"]
            .as_array()
            .expect("is_open_by_shop_type flat dict");
        assert_eq!(is_open_arr.len(), 10);
        assert_eq!(is_open_arr[0], SHOP_TYPE_BILLING_PACK);
        assert_eq!(is_open_arr[1][0]["is_open"], true);
        assert_eq!(is_open_arr[8], SHOP_TYPE_BILLING_SUBSCRIPTION);
        assert_eq!(shop_top["product_list"].as_array().unwrap().len(), 1);

        let unlock_resp =
            handle_save_unlocked_scene(&store, uid, r#"{"unlock_scene_types":[1,2,3]}"#).unwrap();
        let scenes = unlock_resp["user_model"]["user_unlock_scenes_by_enum"]
            .as_array()
            .expect("unlocked scenes dict");
        assert_eq!(scenes.len(), 6);
        assert_eq!(scenes[1]["status"], UNLOCK_SCENE_STATUS_OPENED);
    }

    #[test]
    fn main_story_and_stage_cell_progression_unlocks_and_awards_first_clear_once() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let cfg = RuntimeConfig::default();
        let db_path = std::env::temp_dir().join(format!(
            "idolfestive_story_prog_test_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).expect("open temp userdata");
        let (uid, _) = store
            .create_new_account(&locale, &cfg, None, "TESTCODE1234")
            .expect("create account");

        // 1. Finishing Episode 1 Part 1 marks cell 100101 cleared and awards 10 Star Gems once.
        let resp1 = handle_finish_user_story_main(
            &store,
            uid,
            r#"{"cell_id":100101,"is_auto_mode":true,"member_id":null}"#,
        )
        .expect("finishUserStoryMain first clear");
        let cleared_dict = resp1["user_model_diff"]["user_story_main_by_story_main_id"]
            .as_array()
            .expect("flat KlabDict for cleared main story cells");
        assert!(cleared_dict.contains(&json!(100101)));
        assert_eq!(resp1["first_clear_reward"].as_array().unwrap().len(), 1);
        assert_eq!(resp1["first_clear_reward"][0]["content_amount"], 10);
        assert_eq!(resp1["user_model_diff"]["user_status"]["is_auto_mode"], true);
        assert_eq!(store.list_presents(uid).unwrap().len(), 1);

        // 2. Re-watching the same cell does not award duplicate first-clear gems.
        let resp2 = handle_finish_user_story_main(
            &store,
            uid,
            r#"{"cell_id":100101,"is_auto_mode":false,"member_id":1}"#,
        )
        .expect("finishUserStoryMain repeat");
        assert!(resp2["first_clear_reward"].as_array().unwrap().is_empty());
        assert_eq!(store.list_presents(uid).unwrap().len(), 1);
        let present_id = store.list_presents(uid).unwrap()[0].present_id;
        let claimed = handle_present_receive(
            &store,
            &locale,
            uid,
            &json!({ "ids": [present_id] }).to_string(),
        )
        .expect("present/receive using ids");
        assert_eq!(claimed["present_count"].as_i64(), Some(0));
        assert_eq!(claimed["received_present_items"].as_array().unwrap().len(), 1);
        assert!(store.list_presents(uid).unwrap().is_empty());
        let (persisted, _) = store.load_user_model(uid).unwrap().unwrap();
        assert!(persisted.user_story_main_by_story_main_id.contains_key(&100101));
        assert!(persisted.user_story_main_selected_by_story_main_cell_id.contains_key(&100101));

        // 3. Clearing a Main Story Stage live (with cell_id=100102) marks the stage cell cleared
        // so the following story episode unlocks cleanly. Also verify `/live/resume` returns the
        // full active Live payload (both saved and reconstructed from legacy `active_start_request`).
        let start_payload = r#"{"live_difficulty_id":10001101,"deck_id":1,"cell_id":100102,"partner_user_id":42,"partner_card_master_id":0,"lp_magnification":1,"is_auto_play":true,"is_reference_book":false}"#;
        let started = handle_live_start(&store, &locale, &cfg, None, uid, start_payload).unwrap();
        let started_live_id = started["live"]["live_id"].as_i64().unwrap();

        let resumed = handle_live_resume(&store, &locale, &cfg, None, uid).unwrap();
        assert_eq!(resumed["live"]["live_id"].as_i64(), Some(started_live_id));
        assert_eq!(resumed["live"]["deck_id"].as_i64(), Some(1));
        assert_eq!(resumed["live"]["cell_id"].as_i64(), Some(100102));
        assert!(resumed["live"]["live_stage"].is_object());
        assert_eq!(resumed["partner_user_id"].as_i64(), Some(42));
        assert_eq!(resumed["is_auto_play"].as_bool(), Some(true));
        assert!(resumed["pickup_info"].is_object());
        assert!(resumed["weekday_state"].is_object());

        // Backward-compatibility: if `active_live` is absent (session started on older server),
        // `/live/resume` reconstructs a complete non-null `live` from `active_start_request`.
        store.delete_kv(uid, "live", "active_live").unwrap();
        let rebuilt = handle_live_resume(&store, &locale, &cfg, None, uid).unwrap();
        assert!(rebuilt["live"].is_object());
        assert_eq!(rebuilt["live"]["cell_id"].as_i64(), Some(100102));
        assert!(rebuilt["live"]["live_stage"].is_object());
        assert!(store.get_kv(uid, "live", "active_live").unwrap().is_some());

        let finish_payload = r#"{"live_score":{"current_score":250000,"max_combo":50,"remaining_stamina":1000},"live_finish_status":1}"#;
        let _ = handle_live_finish(&store, &locale, &cfg, uid, false, finish_payload).unwrap();
        assert!(store.get_kv(uid, "live", "active_live").unwrap().is_none());
        assert!(
            store
                .get_kv(uid, "live", "active_start_request")
                .unwrap()
                .is_none()
        );
        let (after_stage, _) = store.load_user_model(uid).unwrap().unwrap();
        assert!(
            after_stage
                .user_story_main_by_story_main_id
                .contains_key(&100102),
            "clearing a story stage live must record its cell_id in user_story_main_by_story_main_id"
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn gacha_draw_populates_radiance_content_on_max_grade_duplicate() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let cfg = RuntimeConfig::default();
        let db_path = std::env::temp_dir().join(format!(
            "test_gacha_radiance_overflow_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).expect("open temp userdata db");
        let (uid, _) = store
            .create_new_account(&locale, &cfg, None, "")
            .expect("create account");

        // Pre-max every card in the first gacha banner to LB5 (grade = 5) so any pull overflows to Radiance.
        let banner = locale
            .serverdata
            .gacha_list
            .first()
            .expect("at least one gacha banner");
        let (mut model, panels) = store.load_user_model(uid).unwrap().unwrap();
        for gid in &banner.gacha_groups {
            if let Some(group) = locale.serverdata.gacha_groups.get(gid) {
                for &cid in &group.card_ids {
                    model.user_card_by_card_id.insert(
                        cid,
                        UserCard {
                            card_master_id: cid,
                            level: 1,
                            grade: CARD_MAX_GRADE,
                            ..Default::default()
                        },
                    );
                }
            }
        }
        store.save_user_model(uid, &model, &panels).unwrap();

        let draw_id = banner
            .client_gacha
            .get("gacha_draws")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|d| d.get("gacha_draw_master_id"))
            .and_then(Value::as_i64)
            .unwrap_or(1);
        let payload = json!({
            "gacha_master_id": banner.gacha_master_id,
            "gacha_draw_master_id": draw_id,
        })
        .to_string();

        let resp = handle_gacha_draw(&store, &locale, &cfg, uid, &payload)
            .expect("gacha draw with LB5 duplicates");
        let cards = resp["result_cards"].as_array().expect("result_cards array");
        assert!(!cards.is_empty());
        for card in cards {
            assert_eq!(card["before_grade"].as_i64(), Some(CARD_MAX_GRADE as i64));
            assert_eq!(card["after_grade"].as_i64(), Some(CARD_MAX_GRADE as i64));
            assert_eq!(card["limit_exceeded"].as_bool(), Some(false));
            assert!(
                card["content"].is_object(),
                "LB5 duplicate must include non-null School Idol Radiance content"
            );
            assert_eq!(
                card["content"]["content_type"].as_i64(),
                Some(CONTENT_TYPE_GRADE_UPPER as i64)
            );
            assert_eq!(card["content"]["content_id"].as_i64(), Some(1800));
            assert!(card["content"]["content_amount"].as_i64().unwrap_or(0) >= 1);
        }

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn bond_level_up_unlocks_bond_episodes_grants_rewards_and_backfills_existing_saves() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let cfg = RuntimeConfig::default();
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory sqlite");
        let (uid, _) = store
            .create_new_account(&locale, &cfg, Some(605_593_901), "")
            .expect("create account");

        // 1. Live bond level-up via add_member_love_point on Maki (#6) from Lv. 1 -> Lv. 5 (489 pts).
        {
            let (mut model, panels) = store.load_user_model(uid).unwrap().unwrap();
            let added = add_member_love_point(&store, &locale, uid, &mut model, &panels, 6, 489);
            assert_eq!(added, 489);
            assert_eq!(model.user_member_by_member_id.get(&6).unwrap().love_level, 5);
            // Maki Bond Episode 1 (Lv. 3, id 1000601) and Episode 2 (Lv. 4, id 1000602) must unlock.
            let ep1 = model
                .user_story_member_by_id
                .get(&1000601)
                .expect("Maki Bond Episode 1 unlocked at Lv. 3");
            assert!(ep1.is_new);
            let ep2 = model
                .user_story_member_by_id
                .get(&1000602)
                .expect("Maki Bond Episode 2 unlocked at Lv. 4");
            assert!(ep2.is_new);
            // Maki Lv. 5 voice (100060004) must unlock directly.
            assert!(
                model.user_voice_by_voice_id.contains_key(&100060004),
                "Maki Lv. 5 voice must unlock directly"
            );
            // Bond level-up trigger must be recorded.
            assert!(
                !model
                    .user_info_trigger_member_love_level_up_by_trigger_id
                    .map
                    .is_empty(),
                "love level-up info trigger must be emitted"
            );
            // Stackable level-up rewards (Memento Pieces 8006 for Lv. 2..=5) go to Present Box.
            let presents = store.list_presents(uid).unwrap();
            assert!(
                presents
                    .iter()
                    .any(|p| p.content_type == CONTENT_TYPE_TRAINING_MATERIAL && p.content_id == 8006),
                "expected Maki Memento Pieces in Present Box on bond level up"
            );
            store.save_user_model(uid, &model, &panels).unwrap();
        }

        // 2. Finishing Maki Bond Episode 1 marks is_new = false, grants clear reward, and emits trigger.
        let presents_before = store.list_presents(uid).unwrap().len();
        let finish_resp = handle_finish_user_story_member(
            &store,
            &locale,
            uid,
            r#"{"story_member_master_id":1000601,"is_auto_mode":true}"#,
        )
        .expect("finishUserStoryMember");
        assert_eq!(finish_resp["user_model"]["user_status"]["is_auto_mode"], true);
        let (after_ep1, _) = store.load_user_model(uid).unwrap().unwrap();
        assert!(!after_ep1.user_story_member_by_id.get(&1000601).unwrap().is_new);
        assert!(
            store.list_presents(uid).unwrap().len() > presents_before,
            "first clear of Bond Episode 1 must grant its reward"
        );

        // 3. Backfill pre-fix save where Maki is already Lv. 5 (489 pts) but user_story_member_by_id is empty.
        let (uid2, _) = store
            .create_new_account(&locale, &cfg, Some(605_593_902), "")
            .expect("create account 2");
        {
            let (mut m2, p2) = store.load_user_model(uid2).unwrap().unwrap();
            let maki = m2.user_member_by_member_id.get_mut(&6).unwrap();
            maki.love_point = 489;
            maki.love_level = 5;
            m2.user_story_member_by_id.map.clear();
            store.save_user_model(uid2, &m2, &p2).unwrap();
        }
        let boot = crate::account::handle_fetch_bootstrap(
            &store,
            &locale,
            &cfg,
            uid2,
            r#"{"bootstrap_fetch_types":[2],"device_token":""}"#,
        )
        .expect("bootstrap backfill");
        let stories_arr = boot["user_model_diff"]["user_story_member_by_id"]
            .as_array()
            .expect("user_story_member_by_id flat dict");
        assert!(stories_arr.contains(&json!(1000601)));
        assert!(stories_arr.contains(&json!(1000602)));

        // Re-running sync after reading Episode 1 must NOT reset `is_new` back to true.
        let _ = handle_finish_user_story_member(
            &store,
            &locale,
            uid2,
            r#"{"story_member_master_id":1000601}"#,
        )
        .unwrap();
        let _ = crate::account::handle_fetch_bootstrap(
            &store,
            &locale,
            &cfg,
            uid2,
            r#"{"bootstrap_fetch_types":[2],"device_token":""}"#,
        )
        .unwrap();
        let (persisted2, _) = store.load_user_model(uid2).unwrap().unwrap();
        assert!(!persisted2.user_story_member_by_id.get(&1000601).unwrap().is_new);
        assert!(persisted2.user_story_member_by_id.get(&1000602).unwrap().is_new);
    }

    #[test]
    fn live_finish_s_rank_win_vs_failure_and_dedicated_live_skip_with_event_story_unlock() {
        let Some(locale) = load_real_en_locale() else {
            return;
        };
        let cfg = RuntimeConfig::default();
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory sqlite");
        let (uid, _) = store
            .create_new_account(&locale, &cfg, Some(605_593_903), "")
            .expect("create account");

        // Activate Marathon Event #30001 and seed progress at 532P (just like user's report).
        let now = Utc::now().timestamp();
        store
            .set_active_event(&idolfestive_userdata::ActiveEventConfig {
                event_id: 30001,
                event_type: EVENT_TYPE1_MARATHON,
                start_at: now - 3600,
                expired_at: now + 86_400 * 5,
                result_at: now + 86_400 * 6,
                end_at: now + 86_400 * 7,
                enable_event_gacha: true,
                rewards_distributed: false,
                rewards_distributed_at: None,
                rewards_distributed_count: 0,
            })
            .expect("activate marathon 30001");
        let mut prog = store.get_or_init_event_progress(30001, uid).unwrap();
        prog.event_point = 532;
        prog.read_story_number = 1;
        store.save_event_progress(&prog).unwrap();

        let (initial_model, _) = store.load_user_model(uid).unwrap().unwrap();
        let initial_exp = initial_model.user_status.exp;
        let initial_gems = initial_model.user_status.free_sns_coin;
        let deck1 = initial_model.user_live_deck_by_id.get(&1).unwrap();
        let deck_cards: Vec<i32> = deck_card_slots_opt(deck1).into_iter().flatten().collect();
        assert_eq!(deck_cards.len(), 9);

        // 1. Start and clear diff 10001101 (It's our miraculous time) with S-Rank 473,345.
        let _ = handle_live_start(
            &store,
            &locale,
            &cfg,
            None,
            uid,
            r#"{"live_difficulty_id":10001101,"deck_id":1,"is_auto_play":false}"#,
        )
        .unwrap();

        let mut card_stat_dict = Vec::new();
        for (i, &cid) in deck_cards.iter().enumerate() {
            card_stat_dict.push(json!(i as i32));
            card_stat_dict.push(json!({
                "card_master_id": cid,
                "got_voltage": if i == 2 { 150_000 } else { 40_000 },
                "skill_triggered_count": 3,
                "appeal_count": 12,
                "recast_squad_effect_count": 1,
                "base_parameter": { "appeal": 10000, "stamina": 10000, "technique": 10000 }
            }));
        }
        let finish_payload = json!({
            "live_finish_status": LIVE_FINISH_STATUS_SUCCEEDED,
            "live_score": {
                "current_score": 473_345,
                "highest_combo_count": 72,
                "remaining_stamina": 12_000,
                "is_perfect_full_combo": false,
                "card_stat_dict": card_stat_dict
            }
        })
        .to_string();

        let win_resp =
            handle_live_finish(&store, &locale, &cfg, uid, false, &finish_payload).unwrap();
        let lr = &win_resp["live_result"];
        assert_eq!(lr["live_finish_status"], LIVE_FINISH_STATUS_SUCCEEDED);
        assert_eq!(lr["before_user_exp"], initial_exp);
        assert_eq!(lr["gain_user_exp"], 8);
        assert!(
            !lr["standard_drops"].as_array().unwrap().is_empty(),
            "S-rank clear must produce standard drops"
        );
        assert!(
            !lr["additional_drops"].as_array().unwrap().is_empty(),
            "90,000 total technique must produce additional drops"
        );
        assert_eq!(lr["mvp"]["card_master_id"], deck_cards[2]);
        assert_eq!(lr["mvp"]["get_voltage"], 150_000);
        assert!(
            !lr["member_love_statuses"].as_array().unwrap().is_empty(),
            "deck members must receive bond statuses"
        );
        let achs = lr["live_result_achievements"].as_array().unwrap();
        assert_eq!(achs[1]["is_currently_achieved"], true);
        assert_eq!(achs[3]["is_currently_achieved"], true);
        assert_eq!(achs[5]["is_currently_achieved"], true);

        let (after_win, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(after_win.user_status.exp, initial_exp + 8);
        assert_eq!(
            after_win.user_status.free_sns_coin,
            initial_gems + 10,
            "first S-rank clear of 10001101 awards 2 + 3 + 5 = 10 achievement Star Gems"
        );
        let uld = after_win
            .user_live_difficulty_by_difficulty_id
            .get(&10001101)
            .unwrap();
        assert_eq!(uld.play_count, 1);
        assert_eq!(uld.clear_count, 1);
        assert_eq!(uld.max_combo, 72);
        assert_eq!(uld.cleared_difficulty_achievement_1, Some(1));
        assert_eq!(uld.cleared_difficulty_achievement_2, Some(2));
        assert_eq!(uld.cleared_difficulty_achievement_3, Some(3));

        let last_deck =
            handle_fetch_live_deck_select(&store, uid, r#"{"live_difficulty_id":10001101}"#)
                .unwrap();
        assert_eq!(
            last_deck["last_play_live_difficulty_deck"]["is_cleared"],
            true
        );

        // 2. Manual FAILURE (live_finish_status = 11) must NOT award EXP, drops, clear_count, MVP, or event points.
        let exp_before_fail = after_win.user_status.exp;
        let ep_before_fail = store
            .get_or_init_event_progress(30001, uid)
            .unwrap()
            .event_point;
        let _ = handle_live_start(
            &store,
            &locale,
            &cfg,
            None,
            uid,
            r#"{"live_difficulty_id":10001101,"deck_id":1,"is_auto_play":false}"#,
        )
        .unwrap();
        let fail_payload = json!({
            "live_finish_status": LIVE_FINISH_STATUS_FAILURE,
            "live_score": {
                "current_score": 50_000,
                "highest_combo_count": 5,
                "remaining_stamina": 0,
                "card_stat_dict": card_stat_dict
            }
        })
        .to_string();
        let fail_resp =
            handle_live_finish(&store, &locale, &cfg, uid, false, &fail_payload).unwrap();
        let flr = &fail_resp["live_result"];
        assert_eq!(flr["live_finish_status"], LIVE_FINISH_STATUS_FAILURE);
        assert_eq!(flr["gain_user_exp"], 0);
        assert!(flr["standard_drops"].as_array().unwrap().is_empty());
        assert!(flr["mvp"].is_null());
        assert!(flr["member_love_statuses"].as_array().unwrap().is_empty());
        assert_eq!(flr["live_result_achievements"][1]["is_currently_achieved"], false);

        let (after_fail, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(after_fail.user_status.exp, exp_before_fail);
        assert_eq!(
            store
                .get_or_init_event_progress(30001, uid)
                .unwrap()
                .event_point,
            ep_before_fail
        );
        let uld_fail = after_fail
            .user_live_difficulty_by_difficulty_id
            .get(&10001101)
            .unwrap();
        assert_eq!(uld_fail.play_count, 2);
        assert_eq!(uld_fail.clear_count, 1);
        assert_eq!(uld_fail.not_cleared_count, 1);

        // 3. Dedicated /live/skip x3 crosses 1,000P, unlocks Event Story Chapter 2, and returns skip_live_result.
        let skip_payload = json!({
            "live_difficulty_master_id": 10001101,
            "deck_id": 1,
            "ticket_use_count": 3,
            "live_event_marathon_status": { "is_use_event_marathon_booster": false }
        })
        .to_string();
        let skip_resp = handle_live_skip(&store, &locale, &cfg, uid, &skip_payload).unwrap();
        assert!(skip_resp.get("live_result").is_none());
        let sr = &skip_resp["skip_live_result"];
        assert_eq!(sr["live_difficulty_master_id"], 10001101);
        assert_eq!(sr["gain_user_exp"], 24);
        assert_eq!(sr["drops"].as_array().unwrap().len(), 3);
        assert!(!sr["drops"][0]["standard_drops"].as_array().unwrap().is_empty());
        assert!(!sr["member_love_statuses"].as_array().unwrap().is_empty());
        assert!(
            sr["active_event_result"]["opened_event_story"].is_object(),
            "crossing 1,000P via skip must report newly opened Chapter 2"
        );
        let prog_after_skip = store.get_or_init_event_progress(30001, uid).unwrap();
        assert!(
            prog_after_skip.event_point >= 1000,
            "event_point={} must exceed 1000P threshold",
            prog_after_skip.event_point
        );
        let (after_skip, _) = store.load_user_model(uid).unwrap().unwrap();
        let marathon_entry = after_skip
            .user_event_marathon_by_event_master_id
            .get(&30001)
            .expect("user_event_marathon entry synced");
        assert!(marathon_entry["opened_story_number"].as_i64().unwrap() >= 2);
        assert!(
            after_skip.user_story_event_history_by_id.contains_key(&2),
            "Chapter 2 (story_event_id=2) must be unlocked in event story history"
        );

        // 4. Reading Chapter 2 via /eventMarathon/finishEventStory advances read_story_number to 2.
        let _ = crate::events::handle_finish_event_story(
            &store,
            &locale,
            uid,
            false,
            r#"{"story_event_master_id":2,"is_auto_mode":true}"#,
        )
        .unwrap();
        let (fetched_ev, rtype) = crate::events::handle_fetch_event_marathon(
            &store,
            &locale,
            uid,
            r#"{"event_id":30001}"#,
        )
        .unwrap();
        assert_eq!(rtype, 0);
        assert_eq!(
            fetched_ev["event_marathon_top_status"]["story_status"]["read_story_number"],
            2
        );
    }
}
