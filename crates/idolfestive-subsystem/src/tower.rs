use anyhow::{Context, Result};
use chrono::Utc;
use idolfestive_core::RuntimeConfig;
use idolfestive_core::enums::*;
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::{Content, UserModel, UserTower};
use idolfestive_userdata::{TowerCardUsedRecord, UserDataStore};
use serde_json::{Value, json};
use std::collections::HashSet;

const PERFORMANCE_DRINK_CONTENT_ID: i32 = 24001;

fn tower_card_used_json(rec: &TowerCardUsedRecord) -> Value {
    json!({
        "card_master_id": rec.card_master_id,
        "used_count": rec.used_count,
        "recovered_count": rec.recovered_count,
        "last_used_at": rec.last_used_at
    })
}

fn build_tower_ranking_user_json(user_id: i32, model: &UserModel) -> Value {
    let st = &model.user_status;
    let rec = model
        .user_card_by_card_id
        .get(&st.recommend_card_master_id);
    json!({
        "user_id": user_id,
        "user_name": st.name,
        "user_rank": st.rank,
        "card_master_id": st.recommend_card_master_id,
        "level": rec.map(|c| c.level).unwrap_or(1),
        "is_awakening": rec.map(|c| c.is_awakening_image).unwrap_or(false),
        "is_all_training_activated": rec.map(|c| c.is_all_training_activated).unwrap_or(false),
        "emblem_master_id": st.emblem_id
    })
}

fn tower_is_voltage_ranked(locale: &LocaleContext, tower_id: i32) -> bool {
    locale
        .masterdata
        .towers
        .get(&tower_id)
        .is_some_and(|t| {
            t.floors
                .iter()
                .any(|f| f.tower_cell_type == TOWER_CELL_TYPE_BONUS_LIVE)
        })
}

fn compute_user_rank_in_tower(
    store: &UserDataStore,
    tower_id: i32,
    user_id: i32,
) -> Result<Option<i32>> {
    let rankings = store.list_tower_voltage_rankings(tower_id, 500)?;
    let mut order = 0i32;
    let mut prev_score = -1i64;
    for (idx, (uid, score)) in rankings.iter().enumerate() {
        if *score != prev_score {
            order = (idx + 1) as i32;
            prev_score = *score;
        }
        if *uid == user_id {
            return Ok(Some(order));
        }
    }
    Ok(None)
}

/// `/tower/fetchTowerSelect` -> client reads tower definitions from local masterdata DB
pub fn handle_tower_fetch_select(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (model, _) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    Ok(json!({
        "user_model_diff": model
    }))
}

/// `/tower/fetchTowerTop` -> advances unlocked floor, returns card PP usage & voltage scores
pub fn handle_tower_fetch_top(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let tower_id = req.get("tower_id").and_then(Value::as_i64).unwrap_or(0) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    let mut is_show_unlock_effect = false;
    let mut entry = model
        .user_tower_by_tower_id
        .get(&tower_id)
        .cloned()
        .unwrap_or(UserTower {
            tower_id,
            ..Default::default()
        });

    if let Some(tower) = locale.masterdata.towers.get(&tower_id) {
        let floor_count = tower.floors.len() as i32;
        if entry.cleared_floor == entry.read_floor && entry.read_floor < floor_count {
            entry.read_floor += 1;
            is_show_unlock_effect = true;
            // Unlock consecutive bonus live floors immediately, matching Go `FetchTowerTop`.
            while entry.read_floor < floor_count {
                let floor_idx = (entry.read_floor - 1).max(0) as usize;
                let is_bonus = tower
                    .floors
                    .get(floor_idx)
                    .is_some_and(|f| f.tower_cell_type == TOWER_CELL_TYPE_BONUS_LIVE);
                if !is_bonus {
                    break;
                }
                entry.read_floor += 1;
            }
        }
        model.user_tower_by_tower_id.insert(tower_id, entry);
        store.save_user_model(user_id, &model, &panels)?;
    }

    let card_rows: Vec<Value> = store
        .list_tower_card_used(user_id, tower_id)?
        .iter()
        .map(tower_card_used_json)
        .collect();

    let (order_val, each_bonus_live_voltage) = if tower_is_voltage_ranked(locale, tower_id) {
        let floor_count = locale
            .masterdata
            .towers
            .get(&tower_id)
            .map(|t| t.floors.len())
            .unwrap_or(0);
        let mut voltages = vec![0i32; floor_count];
        for (floor_no, v) in store.list_tower_floor_voltages(user_id, tower_id)? {
            if floor_no >= 1 && (floor_no as usize) <= voltages.len() {
                voltages[(floor_no - 1) as usize] = v;
            }
        }
        let rank = compute_user_rank_in_tower(store, tower_id, user_id)?.unwrap_or(0);
        (Value::from(rank), voltages)
    } else {
        (Value::Null, Vec::new())
    };

    Ok(json!({
        "tower_card_used_count_rows": card_rows,
        "is_show_unlock_effect": is_show_unlock_effect,
        "user_model_diff": model,
        "order": order_val,
        "each_bonus_live_voltage": each_bonus_live_voltage
    }))
}

/// `/tower/clearedTowerFloor` -> non-live story/still floor clears in DLP
pub fn handle_tower_cleared_floor(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let tower_id = req.get("tower_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let floor_no = req.get("floor_no").and_then(Value::as_i64).unwrap_or(0) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    if tower_id > 0 {
        let mut entry = model
            .user_tower_by_tower_id
            .get(&tower_id)
            .cloned()
            .unwrap_or(UserTower {
                tower_id,
                ..Default::default()
            });
        if floor_no > entry.cleared_floor {
            entry.cleared_floor = floor_no;
        }
        if floor_no > entry.read_floor {
            entry.read_floor = floor_no;
        }
        model.user_tower_by_tower_id.insert(tower_id, entry);
        if let Some(is_auto) = req.get("is_auto_mode").and_then(Value::as_bool) {
            model.user_status.is_auto_mode = is_auto;
        }
        store.save_user_model(user_id, &model, &panels)?;
    }

    Ok(json!({
        "is_show_unlock_effect": false,
        "user_model_diff": model
    }))
}

/// `/tower/recoveryTowerCardUsed` -> restores 1 PP per requested card, deducting Drinks or Gems
pub fn handle_tower_recovery_cards(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let tower_id = req.get("tower_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let card_ids: Vec<i32> = req
        .get("card_master_ids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_i64)
                .map(|v| v as i32)
                .collect()
        })
        .unwrap_or_default();

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    for &cid in &card_ids {
        let mut rec = store.get_tower_card_used(user_id, tower_id, cid)?;
        rec.used_count = (rec.used_count - 1).max(0);
        rec.recovered_count += 1;
        store.upsert_tower_card_used(&rec)?;
    }

    let card_count = card_ids.len() as i32;
    if card_count > 0 && cfg.resource_config().consume_misc_items {
        let drinks_owned = store
            .list_contents(user_id)?
            .get(&(
                CONTENT_TYPE_RECOVERY_TOWER_CARD_USED_COUNT,
                PERFORMANCE_DRINK_CONTENT_ID,
            ))
            .copied()
            .unwrap_or(0);
        let use_drinks = drinks_owned.min(card_count);
        if use_drinks > 0 {
            let new_amt = store.add_content(
                user_id,
                Content {
                    content_type: CONTENT_TYPE_RECOVERY_TOWER_CARD_USED_COUNT,
                    content_id: PERFORMANCE_DRINK_CONTENT_ID,
                    content_amount: -use_drinks,
                },
            )?;
            crate::content::sync_content_into_model(
                &mut model,
                CONTENT_TYPE_RECOVERY_TOWER_CARD_USED_COUNT,
                PERFORMANCE_DRINK_CONTENT_ID,
                new_amt,
            );
        }
        let remaining = card_count - use_drinks;
        if remaining > 0 {
            let cost_per_card = locale
                .masterdata
                .towers
                .get(&tower_id)
                .map(|t| t.recover_cost_by_sns_coin)
                .unwrap_or(5)
                .max(1);
            let gem_cost = remaining * cost_per_card;
            model.user_status.free_sns_coin = (model.user_status.free_sns_coin - gem_cost).max(0);
        }
    }

    if card_count > 0 {
        crate::missions::record_mission_progress(
            locale,
            &mut model,
            MISSION_CLEAR_CONDITION_TYPE_TOWER_RECOVER_PP_FOR_PERSONAL,
            card_count,
        );
    }
    store.save_user_model(user_id, &model, &panels)?;

    let rows: Vec<Value> = store
        .list_tower_card_used(user_id, tower_id)?
        .iter()
        .map(tower_card_used_json)
        .collect();

    Ok(json!({
        "tower_card_used_count_rows": rows,
        "user_model_diff": model
    }))
}

/// `/tower/recoveryTowerCardUsedAll` -> resets all used PP for a tower
pub fn handle_tower_recovery_cards_all(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let tower_id = req.get("tower_id").and_then(Value::as_i64).unwrap_or(0) as i32;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    let rows = store.reset_all_tower_card_used(user_id, tower_id)?;
    crate::missions::record_mission_progress(
        locale,
        &mut model,
        MISSION_CLEAR_CONDITION_TYPE_TOWER_RECOVER_PP_FOR_FREE,
        1,
    );
    store.save_user_model(user_id, &model, &panels)?;

    let row_json: Vec<Value> = rows.iter().map(tower_card_used_json).collect();
    Ok(json!({
        "tower_card_used_count_rows": row_json,
        "user_model_diff": model
    }))
}

/// `/towerRanking/fetchTowerRanking` -> top, around-me, and friends DLP voltage rankings
pub fn handle_tower_ranking_fetch(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let tower_id = req.get("tower_id").and_then(Value::as_i64).unwrap_or(0) as i32;

    let rankings = store.list_tower_voltage_rankings(tower_id, 500)?;
    let mut ranked_cells: Vec<(i32, i32, i32, Value)> = Vec::new();
    let mut prev_score = -1i64;
    let mut order = 0i32;

    for (idx, (uid, score)) in rankings.iter().enumerate() {
        if *score != prev_score {
            order = (idx + 1) as i32;
            prev_score = *score;
        }
        if let Some((m, _)) = store.load_user_model(*uid)? {
            let sum_v = (*score).min(i32::MAX as i64) as i32;
            let cell = json!({
                "order": order,
                "sum_voltage": sum_v,
                "tower_ranking_user": build_tower_ranking_user_json(*uid, &m)
            });
            ranked_cells.push((*uid, order, sum_v, cell));
        }
    }

    let top_ranking_cells: Vec<Value> = ranked_cells
        .iter()
        .take(100)
        .map(|(_, _, _, c)| c.clone())
        .collect();

    let my_pos = ranked_cells.iter().position(|(uid, _, _, _)| *uid == user_id);
    let (my_order, my_ranking_cells) = match my_pos {
        Some(pos) => {
            let low = pos.saturating_sub(100);
            let high = (low + 200).min(ranked_cells.len());
            let cells = ranked_cells[low..high]
                .iter()
                .map(|(_, _, _, c)| c.clone())
                .collect();
            (Value::from(ranked_cells[pos].1), cells)
        }
        None => (Value::Null, Vec::new()),
    };

    let mut friend_set: HashSet<i32> = store.list_friend_user_ids(user_id)?.into_iter().collect();
    friend_set.insert(user_id);

    let mut friend_rows: Vec<(i32, i32, Value)> = ranked_cells
        .iter()
        .filter(|(uid, _, _, _)| friend_set.contains(uid))
        .map(|(uid, _, score, c)| (*uid, *score, c["tower_ranking_user"].clone()))
        .collect();
    friend_rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut friend_ranking_cells = Vec::new();
    let mut f_prev = -1i32;
    let mut f_order = 0i32;
    for (idx, (_, score, user_val)) in friend_rows.into_iter().enumerate() {
        if score != f_prev {
            f_order = (idx + 1) as i32;
            f_prev = score;
        }
        friend_ranking_cells.push(json!({
            "order": f_order,
            "sum_voltage": score,
            "tower_ranking_user": user_val
        }));
    }

    let ranking_border_info = json!([
        {
            "ranking_border_voltage": 0,
            "ranking_border_master_row": {
                "ranking_type": EVENT_COMMON_RANKING_TYPE_ALL,
                "upper_rank": 1,
                "display_order": 1
            }
        },
        {
            "ranking_border_voltage": 0,
            "ranking_border_master_row": {
                "ranking_type": EVENT_COMMON_RANKING_TYPE_FRIEND,
                "upper_rank": 1,
                "display_order": 1
            }
        }
    ]);

    Ok(json!({
        "top_ranking_cells": top_ranking_cells,
        "my_ranking_cells": my_ranking_cells,
        "friend_ranking_cells": friend_ranking_cells,
        "ranking_border_info": ranking_border_info,
        "my_order": my_order
    }))
}

/// Applies DLP tower floor progression, PP card usage, voltage ranking score, and Present Box rewards
/// when a Tower Live Show concludes in `gameplay::handle_live_finish`.
#[allow(clippy::too_many_arguments)]
pub fn record_tower_live_finish(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
    tower_id: i32,
    floor_no: i32,
    current_score: i32,
    target_score: i32,
    start_voltage: i32,
    finish_status: i32,
    used_card_ids: &[i32],
) -> Result<Value> {
    let now = Utc::now().timestamp();
    let tower_floor = locale
        .masterdata
        .towers
        .get(&tower_id)
        .and_then(|t| t.floors.iter().find(|f| f.floor_no == floor_no));

    let is_bonus_live = tower_floor
        .is_some_and(|f| f.tower_cell_type == TOWER_CELL_TYPE_BONUS_LIVE);

    let mut increase_play_count = false;
    let mut award_first_clear = false;

    if finish_status == LIVE_FINISH_STATUS_SUCCEEDED || finish_status == LIVE_FINISH_STATUS_FAILURE {
        let mut entry = model
            .user_tower_by_tower_id
            .get(&tower_id)
            .cloned()
            .unwrap_or(UserTower {
                tower_id,
                ..Default::default()
            });

        if is_bonus_live {
            if finish_status == LIVE_FINISH_STATUS_SUCCEEDED {
                let prev_best = store.get_tower_floor_voltage(user_id, tower_id, floor_no)?;
                if current_score >= target_score && current_score > prev_best {
                    increase_play_count = true;
                    award_first_clear = prev_best == 0;
                    store.upsert_tower_floor_voltage(user_id, tower_id, floor_no, current_score)?;
                }
                crate::missions::record_mission_progress(
                    locale,
                    model,
                    MISSION_CLEAR_CONDITION_TYPE_TOWER_CLEAR_LIVE_STAGE,
                    1,
                );
            }
        } else if current_score >= target_score {
            increase_play_count = true;
            award_first_clear = entry.cleared_floor < floor_no;
            if floor_no > entry.cleared_floor {
                entry.cleared_floor = floor_no;
            }
            if floor_no > entry.read_floor {
                entry.read_floor = floor_no;
            }
            entry.voltage = 0;
            crate::missions::record_mission_progress(
                locale,
                model,
                MISSION_CLEAR_CONDITION_TYPE_TOWER_CLEAR_LIVE_STAGE,
                1,
            );
        } else {
            increase_play_count = true;
            entry.voltage = current_score.max(0);
        }
        model.user_tower_by_tower_id.insert(tower_id, entry);
        crate::missions::record_mission_progress(
            locale,
            model,
            MISSION_CLEAR_CONDITION_TYPE_TOWER_PLAY_LIVE,
            1,
        );
    }

    let mut card_used_rows = Vec::new();
    if increase_play_count {
        for &cid in used_card_ids {
            if cid <= 0 {
                continue;
            }
            let mut rec = store.get_tower_card_used(user_id, tower_id, cid)?;
            rec.used_count += 1;
            rec.last_used_at = now;
            store.upsert_tower_card_used(&rec)?;
            card_used_rows.push(tower_card_used_json(&rec));
        }
    }

    if award_first_clear && let Some(floor) = tower_floor {
        if let Some(clear_id) = floor.clear_reward_id
            && let Some(rewards) = locale.masterdata.tower_clear_rewards.get(&clear_id)
        {
            let trig_id = crate::content::next_trigger_id();
            model.user_info_trigger_basic_by_trigger_id.insert(
                trig_id,
                json!({
                    "trigger_id": trig_id,
                    "info_trigger_type": INFO_TRIGGER_TYPE_TOWER_TOP_CLEAR_REWARD_RECEIVED,
                    "param_int": tower_id
                }),
            );
            for r in rewards {
                store.add_present(
                    user_id,
                    Content {
                        content_type: r.content_type,
                        content_id: r.content_id,
                        content_amount: r.content_amount,
                    },
                    &format!("Dream Live Parade Floor {} Clear Reward", floor_no),
                    30,
                )?;
            }
        }
        if let Some(prog_id) = floor.progress_reward_id
            && let Some(rewards) = locale.masterdata.tower_progress_rewards.get(&prog_id)
        {
            let trig_id = crate::content::next_trigger_id();
            model.user_info_trigger_basic_by_trigger_id.insert(
                trig_id,
                json!({
                    "trigger_id": trig_id,
                    "info_trigger_type": INFO_TRIGGER_TYPE_TOWER_TOP_PROGRESS_REWARD_RECEIVED,
                    "param_int": tower_id
                }),
            );
            for r in rewards {
                store.add_present(
                    user_id,
                    Content {
                        content_type: r.content_type,
                        content_id: r.content_id,
                        content_amount: r.content_amount,
                    },
                    &format!("Dream Live Parade Floor {} Progress Reward", floor_no),
                    30,
                )?;
            }
        }
    }

    Ok(json!({
        "tower_id": tower_id,
        "floor_no": floor_no,
        "total_voltage": current_score,
        "getted_voltage": (current_score - start_voltage).max(0),
        "tower_card_used_counts": card_used_rows
    }))
}
