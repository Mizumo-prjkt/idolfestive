use anyhow::{Context, Result};
use chrono::{Datelike, Utc};
use idolfestive_core::enums::*;
use idolfestive_core::{KlabArray, KlabDict, RuntimeConfig};
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::*;
use idolfestive_userdata::UserDataStore;
use rand::Rng;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::account::default_billing_state_info_json;
use crate::content::{grant_content, increase_member_love_level_limit};

fn empty_friend_view_list_json() -> Value {
    json!({
        "friend_list": [],
        "friend_approval_pending_list": [],
        "friend_application_list": [],
        "recomend_player_list": []
    })
}

fn member_guild_top_status_json(model: &UserModel) -> Value {
    let total_pt = model
        .user_member_guild_by_id
        .iter()
        .find_map(|(_, g)| g.map(|x| x.total_point))
        .unwrap_or(0);
    json!({
        "member_guild_ranking_animation_info": [],
        "member_guild_ranking_result_animation_info": [],
        "is_top_ranking_display": false,
        "member_guild_info": {
            "member_guild_user_ranking_order": 1,
            "member_guild_user_ranking_point": total_pt,
            "daily_coop_point": 0,
            "coop_reward_period_at": null
        }
    })
}

fn member_guild_ranking_json(view_year: i32) -> Value {
    json!({
        "view_year": view_year,
        "next_year": null,
        "previous_year": null,
        "member_guild_ranking_list": []
    })
}

fn build_other_user_json(uid: i32, model: &UserModel) -> Value {
    let st = &model.user_status;
    let rec_cid = st.recommend_card_master_id;
    let rec_card = model.user_card_by_card_id.get(&rec_cid);
    json!({
        "user_id": uid,
        "name": st.name,
        "rank": st.rank.max(1),
        "last_played_at": st.last_login_at,
        "recommend_card_master_id": rec_cid,
        "recommend_card_level": rec_card.map(|c| c.level).unwrap_or(1),
        "is_recommend_card_image_awaken": rec_card.map(|c| c.is_awakening_image).unwrap_or(false),
        "is_recommend_card_all_training_activated": rec_card.map(|c| c.is_all_training_activated).unwrap_or(false),
        "emblem_id": st.emblem_id,
        "is_new": false,
        "introduction_message": st.message,
        "friend_approved_at": null,
        "request_status": 0,
        "is_request_pending": false
    })
}

fn parse_i32_array(val: Option<&Value>) -> Vec<i32> {
    let Some(v) = val else {
        return Vec::new();
    };
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| x.as_i64().map(|n| n as i32))
            .collect();
    }
    Vec::new()
}

fn parse_i64_array(val: Option<&Value>) -> Vec<i64> {
    let Some(v) = val else {
        return Vec::new();
    };
    if let Some(arr) = v.as_array() {
        return arr.iter().filter_map(Value::as_i64).collect();
    }
    Vec::new()
}

// ============================================================================
// Batch A: Training Tree Grade Up, Bond Board, Live MV, Lessons
// ============================================================================

/// `/trainingTree/gradeUpCard` -> `GradeUpCardResponse { user_model_diff }`
pub fn handle_grade_up_card(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let card_id = req
        .get("card_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    let (member_id, plus_level) = locale
        .masterdata
        .cards
        .get(&card_id)
        .map(|c| {
            let plus = locale
                .masterdata
                .card_rarities
                .get(&c.card_rarity_type)
                .map(|r| r.plus_level)
                .unwrap_or(1);
            (c.member_m_id, plus)
        })
        .unwrap_or((1, 1));

    let (before_limit, after_limit) =
        increase_member_love_level_limit(locale, &mut model, member_id, plus_level);

    let mut target_grade = 0i32;
    if let Some(card) = model.user_card_by_card_id.get_mut(&card_id)
        && card.grade < CARD_MAX_GRADE
    {
        card.grade += 1;
        target_grade = card.grade;
    }

    if cfg.resource_config().consume_practice_items
        && target_grade > 0
        && let Some(mc) = locale.masterdata.cards.get(&card_id)
        && let Some(costs) = mc.grade_up_items.get(&target_grade)
    {
        for cost in costs {
            if cost.content_type == CONTENT_TYPE_GAME_MONEY {
                model.user_status.game_money =
                    (model.user_status.game_money - cost.content_amount).max(0);
            } else if cost.content_amount > 0 {
                let new_amt = store.add_content(
                    user_id,
                    Content {
                        content_type: cost.content_type,
                        content_id: cost.content_id,
                        content_amount: -cost.content_amount,
                    },
                )?;
                crate::content::sync_content_into_model(
                    &mut model,
                    cost.content_type,
                    cost.content_id,
                    new_amt,
                );
            }
        }
    }

    let trigger_id = Utc::now()
        .timestamp_nanos_opt()
        .unwrap_or_else(|| Utc::now().timestamp_millis() * 1_000_000);
    model.user_info_trigger_card_grade_up_by_trigger_id.insert(
        trigger_id,
        json!({
            "trigger_id": trigger_id,
            "card_master_id": card_id,
            "before_love_level_limit": before_limit,
            "after_love_level_limit": after_limit
        }),
    );

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model_diff": model }))
}

/// `/member/openMemberLovePanel` -> `OpenMemberLovePanelResponse { member_love_panels, user_model }`
pub fn handle_open_member_love_panel(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let member_id = req.get("member_id").and_then(Value::as_i64).unwrap_or(1) as i32;
    let panel_id = req
        .get("member_love_panel_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let new_cell_ids = parse_i32_array(req.get("member_love_panel_cell_ids"));

    let (mut model, mut panels) = store.load_user_model(user_id)?.context("user not found")?;

    let panel_idx = if let Some(idx) = panels.iter().position(|p| p.member_id == member_id) {
        idx
    } else {
        panels.push(MemberLovePanel {
            member_id,
            member_love_panel_cell_ids: KlabArray::default(),
        });
        panels.len() - 1
    };

    for cid in new_cell_ids {
        if !panels[panel_idx]
            .member_love_panel_cell_ids
            .0
            .contains(&cid)
        {
            panels[panel_idx].member_love_panel_cell_ids.0.push(cid);
        }
    }
    panels[panel_idx]
        .member_love_panel_cell_ids
        .0
        .sort_unstable();

    let unlock_count = panels[panel_idx].member_love_panel_cell_ids.0.len();
    if unlock_count > 0
        && unlock_count % 5 == 0
        && let Some(master_panel) = locale.masterdata.member_love_panels.get(&panel_id)
        && let Some(next_id) = master_panel.next_panel_id
        && let Some(next_panel) = locale.masterdata.member_love_panels.get(&next_id)
    {
        let member_love_level = model
            .user_member_by_member_id
            .get(&member_id)
            .map(|m| m.love_level)
            .unwrap_or(1);
        if next_panel.love_level_master_love_level <= member_love_level {
            let trigger_id = Utc::now()
                .timestamp_nanos_opt()
                .unwrap_or_else(|| Utc::now().timestamp_millis() * 1_000_000);
            model.user_info_trigger_basic_by_trigger_id.insert(
                trigger_id,
                json!({
                    "trigger_id": trigger_id,
                    "info_trigger_type": INFO_TRIGGER_TYPE_MEMBER_LOVE_PANEL_NEW,
                    "param_int": next_id
                }),
            );
        }
    }

    let updated_panel = panels[panel_idx].clone();
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({
        "member_love_panels": [updated_panel],
        "user_model": model
    }))
}

/// `/liveMv/start` -> `StartLiveMvResponse { uniq_id, user_model_diff }`
pub fn handle_live_mv_start(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (model, _) = store.load_user_model(user_id)?.context("user not found")?;
    let uniq_id = Utc::now()
        .timestamp_nanos_opt()
        .unwrap_or_else(|| Utc::now().timestamp_millis() * 1_000_000);
    Ok(json!({
        "uniq_id": uniq_id,
        "user_model_diff": model
    }))
}

#[derive(Debug, Default, Deserialize)]
struct SaveLiveMvDeckWire {
    #[serde(default)]
    live_master_id: i32,
    #[serde(default)]
    live_mv_deck_type: i32,
    #[serde(default)]
    member_master_id_by_pos: KlabDict<i32, i32>,
    #[serde(default)]
    suit_master_id_by_pos: KlabDict<i32, Option<i32>>,
    #[serde(default)]
    view_status_by_pos: KlabDict<i32, i32>,
}

/// `/liveMv/saveDeck` -> `UserModelResponse { user_model }`
pub fn handle_live_mv_save_deck(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: SaveLiveMvDeckWire = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    let mut deck = UserLiveMvDeck {
        live_master_id: req.live_master_id,
        ..Default::default()
    };
    for (&pos, mid_opt) in req.member_master_id_by_pos.iter() {
        let Some(&mid) = mid_opt else {
            continue;
        };
        match pos {
            1 => deck.member_master_id_1 = Some(mid),
            2 => deck.member_master_id_2 = Some(mid),
            3 => deck.member_master_id_3 = Some(mid),
            4 => deck.member_master_id_4 = Some(mid),
            5 => deck.member_master_id_5 = Some(mid),
            6 => deck.member_master_id_6 = Some(mid),
            7 => deck.member_master_id_7 = Some(mid),
            8 => deck.member_master_id_8 = Some(mid),
            9 => deck.member_master_id_9 = Some(mid),
            10 => deck.member_master_id_10 = Some(mid),
            11 => deck.member_master_id_11 = Some(mid),
            12 => deck.member_master_id_12 = Some(mid),
            _ => {}
        }
    }
    for (&pos, sid_opt) in req.suit_master_id_by_pos.iter() {
        let sid = sid_opt.and_then(|s| *s);
        match pos {
            1 => deck.suit_master_id_1 = sid,
            2 => deck.suit_master_id_2 = sid,
            3 => deck.suit_master_id_3 = sid,
            4 => deck.suit_master_id_4 = sid,
            5 => deck.suit_master_id_5 = sid,
            6 => deck.suit_master_id_6 = sid,
            7 => deck.suit_master_id_7 = sid,
            8 => deck.suit_master_id_8 = sid,
            9 => deck.suit_master_id_9 = sid,
            10 => deck.suit_master_id_10 = sid,
            11 => deck.suit_master_id_11 = sid,
            12 => deck.suit_master_id_12 = sid,
            _ => {}
        }
    }
    for (&pos, view_opt) in req.view_status_by_pos.iter() {
        let Some(&view_status) = view_opt else {
            continue;
        };
        if req.member_master_id_by_pos.get(&pos).copied() == Some(MEMBER_MASTER_ID_RINA)
            && let Some(rina) = model
                .user_member_by_member_id
                .get_mut(&MEMBER_MASTER_ID_RINA)
        {
            rina.view_status = view_status;
        }
    }

    if req.live_mv_deck_type == LIVE_MV_DECK_TYPE_ORIGINAL {
        model
            .user_live_mv_deck_by_id
            .insert(req.live_master_id, deck);
    } else {
        model
            .user_live_mv_deck_custom_by_id
            .insert(req.live_master_id, deck);
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

#[derive(Debug, Default, Deserialize)]
struct SaveLessonDeckWire {
    #[serde(default)]
    deck_id: i32,
    #[serde(default)]
    card_master_ids: KlabDict<i32, Option<i32>>,
}

fn lesson_deck_slots(deck: &UserLessonDeck) -> [Option<i32>; 9] {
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

/// `/lesson/saveDeck` -> `UserModelResponse { user_model }`
pub fn handle_lesson_save_deck(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: SaveLessonDeckWire = serde_json::from_str(raw_payload).unwrap_or_default();
    let deck_id = req.deck_id.max(1);
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    let mut deck = model
        .user_lesson_deck_by_id
        .get(&deck_id)
        .cloned()
        .unwrap_or(UserLessonDeck {
            user_lesson_deck_id: deck_id,
            name: format!("Deck {}", deck_id),
            ..Default::default()
        });
    for (&pos, cid_opt) in req.card_master_ids.iter() {
        let cid = cid_opt.and_then(|c| *c);
        match pos {
            1 => deck.card_master_id_1 = cid,
            2 => deck.card_master_id_2 = cid,
            3 => deck.card_master_id_3 = cid,
            4 => deck.card_master_id_4 = cid,
            5 => deck.card_master_id_5 = cid,
            6 => deck.card_master_id_6 = cid,
            7 => deck.card_master_id_7 = cid,
            8 => deck.card_master_id_8 = cid,
            9 => deck.card_master_id_9 = cid,
            _ => {}
        }
    }
    model.user_lesson_deck_by_id.insert(deck_id, deck);
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/lesson/changeDeckNameLessonDeck` -> `(Value, response_type)`
pub fn handle_lesson_rename_deck(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let deck_id = req.get("deck_id").and_then(Value::as_i64).unwrap_or(1) as i32;
    let name = req.get("deck_name").and_then(Value::as_str).unwrap_or("");

    if locale.serverdata.contains_ng_word(name) {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_NAME_CONTAINS_NG_WORD }),
            1,
        ));
    }

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    let mut deck = model
        .user_lesson_deck_by_id
        .get(&deck_id)
        .cloned()
        .unwrap_or(UserLessonDeck {
            user_lesson_deck_id: deck_id,
            ..Default::default()
        });
    deck.name = name.to_string();
    model.user_lesson_deck_by_id.insert(deck_id, deck);
    store.save_user_model(user_id, &model, &panels)?;
    Ok((json!({ "user_model": model }), 0))
}

/// `/lesson/executeLesson` -> `ExecuteLessonResponse`
pub fn handle_lesson_execute(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let selected_deck_id = req
        .get("selected_deck_id")
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32;
    let is_three_times = req
        .get("is_three_times")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let repeat_count = if is_three_times { 3 } else { 1 };

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    if cfg.resource_config().consume_ap {
        model.user_status.activity_point_count =
            (model.user_status.activity_point_count - repeat_count).max(0);
    }
    model.user_status.lesson_resume_status = TOP_PRIORITY_PROCESS_STATUS_LESSON;

    let deck_cards: [Option<i32>; 9] = model
        .user_lesson_deck_by_id
        .get(&selected_deck_id)
        .map(lesson_deck_slots)
        .unwrap_or([None; 9]);
    let fallback_card = model
        .user_card_by_card_id
        .iter()
        .next()
        .map(|(&cid, _)| cid)
        .unwrap_or(100011001);

    let mut actions_dict: Vec<Value> = Vec::with_capacity(8);
    let mut rarity_dict: Vec<Value> = Vec::with_capacity(8);
    for lesson_step in 1..=4i32 {
        let key = lesson_step % 4;
        let mut actions = Vec::with_capacity(9);
        for (idx, slot) in deck_cards.iter().enumerate() {
            actions.push(json!({
                "card_master_id": slot.unwrap_or(fallback_card),
                "position": (idx + 1) as i32,
                "is_added_passive_skill": false,
                "is_added_special_passive_skill": false,
                "is_rankuped_passive_skill": false,
                "is_rankuped_special_passive_skill": false,
                "is_promoted_skill": false,
                "max_rarity": null,
                "up_count": 0
            }));
        }
        actions_dict.push(json!(key));
        actions_dict.push(Value::Array(actions));

        rarity_dict.push(json!(key));
        if key == 0 {
            rarity_dict.push(json!([]));
        } else {
            rarity_dict.push(json!([
                LESSON_DROP_RARITY_TYPE_RARE1,
                LESSON_DROP_RARITY_TYPE_RARE1,
                LESSON_DROP_RARITY_TYPE_RARE2
            ]));
        }
    }

    // Grant real SIFAS training materials from `m_training_material` (1700 = Skill Book,
    // 1900/1901/1902 = Macarons) plus Gold (1100) and Card EXP (1200) so Unity's
    // `ContentDM.GetItemVO` always resolves valid masterdata entries.
    // Match Go client.LessonDropItem flat JSON schema (`content_type`, `content_id`,
    // `content_amount`, `drop_rarity`, `is_subscription`) required by DeserializeLessonDropItem.
    let drop_items = vec![
        (CONTENT_TYPE_TRAINING_MATERIAL, 1900, 10 * repeat_count),
        (CONTENT_TYPE_TRAINING_MATERIAL, 1901, 5 * repeat_count),
        (CONTENT_TYPE_TRAINING_MATERIAL, 1902, 2 * repeat_count),
        (CONTENT_TYPE_TRAINING_MATERIAL, 1700, 2 * repeat_count),
        (CONTENT_TYPE_GAME_MONEY, 1100, 5000 * repeat_count),
        (CONTENT_TYPE_CARD_EXP, 1200, 5000 * repeat_count),
    ];
    let mut drop_item_list = Vec::new();
    for (ct, cid, amt) in drop_items {
        let _ = grant_content(
            store,
            locale,
            user_id,
            &mut model,
            Content {
                content_type: ct,
                content_id: cid,
                content_amount: amt,
            },
        );
        drop_item_list.push(json!({
            "content_type": ct,
            "content_id": cid,
            "content_amount": amt,
            "drop_rarity": LESSON_DROP_RARITY_TYPE_RARE1,
            "is_subscription": false
        }));
    }

    // Match Go user_lesson.ExecuteLesson: offer the 12 meta insight passive skills per slot (1..=9).
    const META_INSIGHT_SKILLS: &[i32] = &[
        30000482, 30000517, 30000502, 30000507, 30000492, 30000512, 30000044, 30000485, 30000520,
        30000510, 30000495, 30000045,
    ];
    let mut drop_skill_list = Vec::with_capacity(9 * META_INSIGHT_SKILLS.len());
    for position in 1..=9i32 {
        for &skill_id in META_INSIGHT_SKILLS {
            drop_skill_list.push(json!({
                "position": position,
                "passive_skill_id": skill_id
            }));
        }
    }

    let pending_result = json!({
        "selected_deck_id": selected_deck_id,
        "drop_item_list": drop_item_list,
        "drop_skill_list": drop_skill_list
    });
    store.set_kv(user_id, "lesson", "pending_result", &pending_result)?;
    crate::missions::record_mission_progress(
        locale,
        &mut model,
        MISSION_CLEAR_CONDITION_TYPE_COUNT_LESSON,
        1,
    );
    store.save_user_model(user_id, &model, &panels)?;

    Ok(json!({
        "user_model_diff": model,
        "lesson_menu_actions": actions_dict,
        "lesson_drop_rarity_list": rarity_dict,
        "is_subscription": false
    }))
}

/// `/lesson/resultLesson` -> `LessonResultResponse`
pub fn handle_lesson_result(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let pending = store.get_kv(user_id, "lesson", "pending_result")?;

    let (model, _) = store.load_user_model(user_id)?.context("user not found")?;

    let selected_deck_id = pending
        .as_ref()
        .and_then(|v| v.get("selected_deck_id"))
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32;
    let raw_items = pending
        .as_ref()
        .and_then(|v| v.get("drop_item_list"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let drop_item_list: Vec<Value> = raw_items
        .into_iter()
        .map(|item| {
            let mut normalized = if item.get("content_type").is_some() {
                item
            } else if let Some(inner) = item.get("content") {
                json!({
                    "content_type": inner.get("content_type").and_then(Value::as_i64).unwrap_or(CONTENT_TYPE_TRAINING_MATERIAL as i64),
                    "content_id": inner.get("content_id").and_then(Value::as_i64).unwrap_or(1900),
                    "content_amount": inner.get("content_amount").and_then(Value::as_i64).unwrap_or(1),
                    "drop_rarity": item.get("drop_rarity").and_then(Value::as_i64).unwrap_or(LESSON_DROP_RARITY_TYPE_RARE1 as i64),
                    "is_subscription": false
                })
            } else {
                item
            };
            // Repair any legacy cached placeholder IDs (1001/2001/3001) to real m_training_material IDs.
            if normalized.get("content_type").and_then(Value::as_i64)
                == Some(CONTENT_TYPE_TRAINING_MATERIAL as i64)
                && let Some(cid) = normalized.get("content_id").and_then(Value::as_i64)
            {
                let fixed_cid = match cid {
                    1001 => Some(1900),
                    2001 => Some(1901),
                    3001 => Some(1902),
                    _ => None,
                };
                if let Some(fc) = fixed_cid
                    && let Some(obj) = normalized.as_object_mut()
                {
                    obj.insert("content_id".to_string(), json!(fc));
                }
            }
            normalized
        })
        .collect();
    let drop_skill_list = pending
        .as_ref()
        .and_then(|v| v.get("drop_skill_list"))
        .cloned()
        .unwrap_or_else(|| json!([]));

    Ok(json!({
        "user_model_diff": model,
        "selected_deck_id": selected_deck_id,
        "drop_item_list": drop_item_list,
        "drop_skill_list": drop_skill_list
    }))
}

#[derive(Debug, Default, Deserialize)]
struct SkillEditResultWire {
    #[serde(default)]
    selected_skill_ids: KlabDict<i32, Vec<i32>>,
}

/// `/lesson/skillEditResult` -> `UserModelResponse { user_model }`
pub fn handle_lesson_skill_edit_result(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: SkillEditResultWire = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    model.user_status.lesson_resume_status = TOP_PRIORITY_PROCESS_STATUS_NONE;
    store.delete_kv(user_id, "lesson", "pending_result")?;

    for (&card_id, skills_opt) in req.selected_skill_ids.iter() {
        let Some(skills) = skills_opt else {
            continue;
        };
        if let Some(card) = model.user_card_by_card_id.get_mut(&card_id) {
            card.additional_passive_skill_1_id = skills.first().copied().unwrap_or(0);
            card.additional_passive_skill_2_id = skills.get(1).copied().unwrap_or(0);
            card.additional_passive_skill_3_id = skills.get(2).copied().unwrap_or(0);
            card.additional_passive_skill_4_id = skills.get(3).copied().unwrap_or(0);
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

// ============================================================================
// Batch B: Accessories (PowerUp, RarityUp, Melt, Unequip, Lock, New, Box Limit)
// ============================================================================

fn unequip_accessory_from_all_parties(model: &mut UserModel, acc_id: i64) {
    for (_, party_opt) in model.user_live_party_by_id.map.iter_mut() {
        let Some(party) = party_opt.as_mut() else {
            continue;
        };
        if party.user_accessory_id_1 == Some(acc_id) {
            party.user_accessory_id_1 = None;
        }
        if party.user_accessory_id_2 == Some(acc_id) {
            party.user_accessory_id_2 = None;
        }
        if party.user_accessory_id_3 == Some(acc_id) {
            party.user_accessory_id_3 = None;
        }
    }
}

/// `/accessory/powerUp` -> `AccessoryPowerUpResponse`
pub fn handle_accessory_power_up(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let target_id = req
        .get("user_accessory_id")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let fodder_ids = parse_i64_array(req.get("power_up_user_accessory_ids"));
    let item_count: i32 = req
        .get("accessory_level_up_items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.get("amount").and_then(Value::as_i64).map(|n| n as i32))
                .sum()
        })
        .unwrap_or(0);

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    let mut do_level_up = false;
    let mut do_grade_up = false;
    let mut do_skill_processed = false;
    let mut do_skill_level_up = false;

    let mut rng = rand::thread_rng();
    let success = match rng.gen_range(0..3) {
        1 => ACCESSORY_LEVEL_UP_SUCCESS_BIG_SUCCESS,
        2 => ACCESSORY_LEVEL_UP_SUCCESS_SUPER_SUCCESS,
        _ => ACCESSORY_LEVEL_UP_SUCCESS_NORMAL_SUCCESS,
    };

    let mut consumed_fodder_ids: Vec<i64> = Vec::new();
    if let Some(mut target) = model
        .user_accessory_by_user_accessory_id
        .get(&target_id)
        .cloned()
    {
        let master = locale
            .masterdata
            .accessories
            .get(&target.accessory_master_id);
        let max_grade = master.map(|m| m.max_grade).unwrap_or(5);
        let mut exp_gain: i32 = item_count.saturating_mul(250);

        for fid in fodder_ids {
            if fid == target_id {
                continue;
            }
            if let Some(fodder) = model.user_accessory_by_user_accessory_id.get(&fid).cloned() {
                if fodder.accessory_master_id == target.accessory_master_id
                    && target.grade < max_grade
                {
                    target.grade = (target.grade + 1 + fodder.grade).min(max_grade);
                    do_grade_up = true;
                }
                exp_gain = exp_gain.saturating_add(500 + fodder.level.saturating_mul(100));
                unequip_accessory_from_all_parties(&mut model, fid);
                model
                    .user_accessory_by_user_accessory_id
                    .map
                    .shift_remove(&fid);
                consumed_fodder_ids.push(fid);
            }
        }

        if success == ACCESSORY_LEVEL_UP_SUCCESS_BIG_SUCCESS {
            exp_gain = exp_gain.saturating_mul(3) / 2;
        } else if success == ACCESSORY_LEVEL_UP_SUCCESS_SUPER_SUCCESS {
            exp_gain = exp_gain.saturating_mul(2);
        }

        let max_level = master
            .and_then(|m| {
                m.grades
                    .iter()
                    .find(|g| g.grade == target.grade)
                    .or_else(|| m.grades.last())
            })
            .map(|g| g.max_level)
            .unwrap_or(40 + target.grade * 10);

        let before_level = target.level;
        target.exp = target.exp.saturating_add(exp_gain);
        if let Some(m) = master
            && !m.level_exp.is_empty()
        {
            while target.level < max_level {
                let next_idx = target.level as usize;
                if let Some(&req_exp) = m.level_exp.get(next_idx) {
                    if req_exp <= target.exp {
                        target.level += 1;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
        } else if exp_gain > 0 && target.level < max_level {
            target.level = (target.level + (exp_gain / 250).max(1)).min(max_level);
        }
        if target.level > before_level {
            do_level_up = true;
        }

        if let Some(sk_lvl) = target.passive_skill_1_level
            && sk_lvl < 20
        {
            do_skill_processed = true;
            if do_grade_up || rng.gen_bool(0.35) {
                target.passive_skill_1_level = Some(sk_lvl + 1);
                do_skill_level_up = true;
            }
        }

        model
            .user_accessory_by_user_accessory_id
            .insert(target_id, target);
    }

    crate::missions::record_mission_progress(
        locale,
        &mut model,
        MISSION_CLEAR_CONDITION_TYPE_COUNT_ACCESSORY_LEVEL_UP,
        1,
    );
    store.save_user_model(user_id, &model, &panels)?;
    let mut resp_model = model;
    for fid in consumed_fodder_ids {
        resp_model
            .user_accessory_by_user_accessory_id
            .insert_null(fid);
    }
    Ok(json!({
        "success": success,
        "do_power_up": {
            "do_level_up": do_level_up,
            "do_grade_up": do_grade_up,
            "do_add_skill": false,
            "do_skill_processed": do_skill_processed,
            "do_skill_level_up": do_skill_level_up
        },
        "user_model_diff": resp_model
    }))
}

/// `/accessory/rarityUp` -> `AccessoryRarityUpResponse`
pub fn handle_accessory_rarity_up(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let target_id = req
        .get("user_accessory_id")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    let mut before_rarity = ACCESSORY_RARITY_RARE;
    let mut after_rarity = ACCESSORY_RARITY_S_RARE;
    let mut do_add_skill = false;

    if let Some(mut acc) = model
        .user_accessory_by_user_accessory_id
        .get(&target_id)
        .cloned()
        && let Some(master) = locale.masterdata.accessories.get(&acc.accessory_master_id)
    {
        before_rarity = master.rarity_type;
        if let Some(ru) = &master.rarity_up
            && let Some(after_master) = locale
                .masterdata
                .accessories
                .get(&ru.after_accessory_master_id)
        {
            after_rarity = after_master.rarity_type;
            let grade0 = after_master.grades.first();
            let next_sk1 = grade0.and_then(|g| g.passive_skill_1_master_id);
            let next_sk2 = grade0.and_then(|g| g.passive_skill_2_master_id);
            do_add_skill = acc.passive_skill_1_id != next_sk1;

            acc.accessory_master_id = after_master.id;
            acc.level = 1;
            acc.exp = 0;
            acc.grade = 0;
            acc.passive_skill_1_id = next_sk1;
            acc.passive_skill_1_level = next_sk1.map(|_| 1);
            acc.passive_skill_2_id = next_sk2;
            acc.passive_skill_2_level = next_sk2.map(|_| 1);
            acc.acquired_at = Utc::now().timestamp();
            model
                .user_accessory_by_user_accessory_id
                .insert(target_id, acc);
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({
        "do_rarity_up": {
            "before_accessory_rarity": before_rarity,
            "after_accessory_rarity": after_rarity,
            "do_rarity_up_add_skill": do_add_skill
        },
        "user_model_diff": model
    }))
}

/// `/accessory/melt` -> `UserModelResponse`
pub fn handle_accessory_melt(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let ids = parse_i64_array(req.get("user_accessory_ids"));
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    let mut deleted_ids: Vec<i64> = Vec::new();
    for id in ids {
        if let Some(acc) = model.user_accessory_by_user_accessory_id.get(&id).cloned() {
            if let Some(master) = locale.masterdata.accessories.get(&acc.accessory_master_id)
                && let Some(melt_group_id) = master
                    .melt_group_ids
                    .get(acc.grade.max(0) as usize)
                    .or_else(|| master.melt_group_ids.first())
                && let Some(rewards) = locale.masterdata.accessory_melt_groups.get(melt_group_id)
            {
                for reward in rewards {
                    grant_content(
                        store,
                        locale,
                        user_id,
                        &mut model,
                        Content {
                            content_type: reward.content_type,
                            content_id: reward.content_id,
                            content_amount: reward.content_amount,
                        },
                    )?;
                }
            }
            unequip_accessory_from_all_parties(&mut model, id);
            model
                .user_accessory_by_user_accessory_id
                .map
                .shift_remove(&id);
            deleted_ids.push(id);
        }
    }

    if !deleted_ids.is_empty() {
        crate::missions::record_mission_progress(
            locale,
            &mut model,
            MISSION_CLEAR_CONDITION_TYPE_COUNT_ACCESSORY_MELT,
            deleted_ids.len() as i32,
        );
    }
    store.save_user_model(user_id, &model, &panels)?;
    // KLab client merges `user_model` dictionaries: emit `[id, null]` tombstones
    // so Unity removes the melted accessories from its local inventory immediately.
    let mut resp_model = model;
    for id in deleted_ids {
        resp_model
            .user_accessory_by_user_accessory_id
            .insert_null(id);
    }
    Ok(json!({ "user_model": resp_model }))
}

/// `/accessory/allUnequip` -> `UserModelResponse`
pub fn handle_accessory_all_unequip(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let acc_id = req
        .get("user_accessory_id")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    unequip_accessory_from_all_parties(&mut model, acc_id);
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/accessory/updateIsLock` -> `UserModelResponse`
pub fn handle_accessory_update_is_lock(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let acc_id = req
        .get("user_accessory_id")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let is_lock = req.get("is_lock").and_then(Value::as_bool).unwrap_or(false);
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    if let Some(acc) = model.user_accessory_by_user_accessory_id.get_mut(&acc_id) {
        acc.is_lock = is_lock;
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/accessory/updateIsNew` -> `EmptyResponse`
pub fn handle_accessory_update_is_new(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let ids = parse_i64_array(req.get("user_accessory_ids"));
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    if ids.is_empty() {
        for (_, acc_opt) in model.user_accessory_by_user_accessory_id.map.iter_mut() {
            if let Some(acc) = acc_opt.as_mut() {
                acc.is_new = false;
            }
        }
    } else {
        for id in ids {
            if let Some(acc) = model.user_accessory_by_user_accessory_id.get_mut(&id) {
                acc.is_new = false;
            }
        }
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({}))
}

/// `/user/addAccessoryBoxLimit` -> `UserModelResponse`
pub fn handle_add_accessory_box_limit(
    store: &UserDataStore,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let count = req
        .get("count")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .clamp(1, 50) as i32;
    let delta = count * 10;
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    model.user_status.accessory_box_additional = model
        .user_status
        .accessory_box_additional
        .saturating_add(delta);
    if cfg.resource_config().consume_gacha_currency {
        model.user_status.free_sns_coin = (model.user_status.free_sns_coin - delta).max(0);
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

// ============================================================================
// Batch C: QoL, Playlist, Profile Live, Item Lookup, Billing, Member Theme
// ============================================================================

/// `/live/updatePlayList` -> `UpdatePlayListResponse { is_success, user_model_diff }`
pub fn handle_live_update_play_list(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let live_id = req
        .get("live_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let group_num = req.get("group_num").and_then(Value::as_i64).unwrap_or(1) as i32;
    let is_set = req.get("is_set").and_then(Value::as_bool).unwrap_or(true);

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    let entry_id = group_num.saturating_mul(100_000).saturating_add(live_id);
    if is_set {
        model.user_play_list_by_id.insert(
            entry_id,
            UserPlayList {
                user_play_list_id: entry_id,
                group_num,
                live_id,
            },
        );
    } else {
        model.user_play_list_by_id.map.shift_remove(&entry_id);
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({
        "is_success": true,
        "user_model_diff": model
    }))
}

/// `/live/recoverDailyLiveMusicPlayable` -> `RecoverDailyLiveMusicPlayableResponse`
pub fn handle_recover_daily_live(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let live_id = req.get("live_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    let daily_def = locale
        .masterdata
        .live_dailies
        .values()
        .find(|d| d.live_id == live_id);
    let daily_master_id = daily_def.map(|d| d.id).unwrap_or(live_id);
    let limit_count = daily_def.map(|d| d.limit_count).unwrap_or(5).max(1);
    let max_recover = daily_def
        .map(|d| d.max_limit_count_recover)
        .unwrap_or(5)
        .max(1);

    if cfg.resource_config().consume_daily_live_limit {
        let gem_cost = locale
            .masterdata
            .constant_int
            .get(&CONSTANT_INT_SNS_COIN_FOR_LP_RECOVER)
            .copied()
            .unwrap_or(10)
            .max(1);
        model.user_status.free_sns_coin = (model.user_status.free_sns_coin - gem_cost).max(0);
        store.save_user_model(user_id, &model, &panels)?;
    }

    let now_utc = Utc::now();
    let (_, next_weekday_at) = crate::login_bonus::compute_weekday_state(cfg, now_utc);
    let day_key = crate::login_bonus::server_day_key(cfg, now_utc);
    let rec = store.recover_live_daily_play(user_id, daily_master_id, &day_key, max_recover)?;
    let remaining_recovery = if cfg.resource_config().consume_daily_live_limit {
        (max_recover - rec.recovery_count).max(0)
    } else {
        max_recover
    };
    Ok(json!({
        "user_model_diff": model,
        "live_daily": {
            "live_daily_master_id": daily_master_id,
            "live_master_id": live_id,
            "end_at": next_weekday_at,
            "remaining_play_count": limit_count,
            "remaining_recovery_count": remaining_recovery
        }
    }))
}

/// `/userProfile/setScoreLive` and `/userProfile/setCommboLive` -> `SetLiveResponse`
pub fn handle_set_profile_live(
    store: &UserDataStore,
    user_id: i32,
    is_combo: bool,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let diff_id = req
        .get("live_difficulty_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    let mut prof = model
        .user_set_profile_by_id
        .get(&1)
        .cloned()
        .unwrap_or(UserSetProfile {
            user_set_profile_id: 1,
            ..Default::default()
        });
    if is_combo {
        prof.commbo_live_difficulty_id = diff_id;
    } else {
        prof.voltage_live_difficulty_id = diff_id;
    }
    model.user_set_profile_by_id.insert(1, prof);
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "live_difficulty_master_id": diff_id }))
}

/// `/card/getOtherUserCard` -> `FetchOtherUserCardResponse { other_user_card }`
pub fn handle_get_other_user_card(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let target_uid = req
        .get("user_id")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .filter(|&id| id > 0)
        .unwrap_or(user_id);
    let card_id = req
        .get("card_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(100011001) as i32;

    let loaded = store
        .load_user_model(target_uid)?
        .or(store.load_user_model(user_id)?);
    let (card_opt, panels) = match loaded {
        Some((m, p)) => (m.user_card_by_card_id.get(&card_id).cloned(), p),
        None => (None, Vec::new()),
    };

    let c = card_opt.unwrap_or(UserCard {
        card_master_id: card_id,
        level: 1,
        active_skill_level: 1,
        passive_skill_a_level: 1,
        passive_skill_b_level: 1,
        passive_skill_c_level: 1,
        ..Default::default()
    });
    let mut add_skills = Vec::new();
    for s in [
        c.additional_passive_skill_1_id,
        c.additional_passive_skill_2_id,
        c.additional_passive_skill_3_id,
        c.additional_passive_skill_4_id,
    ] {
        if s > 0 {
            add_skills.push(s);
        }
    }

    Ok(json!({
        "other_user_card": {
            "card_master_id": c.card_master_id,
            "level": c.level.max(1),
            "grade": c.grade,
            "love_level": 1,
            "is_awakening": c.is_awakening,
            "is_awakening_image": c.is_awakening_image,
            "is_all_training_activated": c.is_all_training_activated,
            "active_skill_level": c.active_skill_level.max(1),
            "passive_skill_levels": [c.passive_skill_a_level.max(1), c.passive_skill_b_level, c.passive_skill_c_level],
            "additional_passive_skill_ids": add_skills,
            "max_free_passive_skill": c.max_free_passive_skill,
            "training_stamina": c.training_life,
            "training_appeal": c.training_attack,
            "training_technique": c.training_dexterity,
            "member_love_panels": panels
        }
    }))
}

/// `/billing/fetchBillingHistory` -> `BillingHistoryResponse`
pub fn handle_fetch_billing_history() -> Value {
    json!({
        "billing_balance_history_list": [],
        "billing_deposit_history_list": [],
        "billing_consume_history_list": []
    })
}

/// `/billing/updateSubscription` -> `UpdateSubscriptionResponse`
pub fn handle_update_subscription(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (model, _) = store.load_user_model(user_id)?.context("user not found")?;
    Ok(json!({
        "user_model": model,
        "billing_state_info": default_billing_state_info_json()
    }))
}

/// `/communicationMember/setTheme` -> persists suit + custom background on `UserMember`
pub fn handle_communication_set_theme(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let member_id = req
        .get("member_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let suit_id = req
        .get("suit_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let bg_id = req
        .get("custom_background_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    if let Some(m) = model.user_member_by_member_id.get_mut(&member_id) {
        if suit_id > 0 {
            m.suit_master_id = suit_id;
        }
        if bg_id > 0 {
            m.custom_background_master_id = bg_id;
        }
    }
    if bg_id > 0
        && let Some(bg) = model.user_custom_background_by_id.get_mut(&bg_id)
    {
        bg.is_new = false;
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/navi/saveUserNaviVoice` -> clears `is_new` on specified voice IDs
pub fn handle_save_user_navi_voice(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let ids = parse_i32_array(req.get("navi_voice_master_ids"));
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    for vid in ids {
        if let Some(v) = model.user_voice_by_voice_id.get_mut(&vid) {
            v.is_new = false;
        }
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/dailyTheater/fetchDailyTheater` -> `FetchDailyTheaterResponse` (or recoverable exception)
pub fn handle_fetch_daily_theater(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let requested_id = req
        .get("daily_theater_id")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .filter(|&v| v > 0);

    let theater = match requested_id {
        Some(id) => {
            locale
                .custom_daily_theater
                .resolve_by_id(&locale.serverdata, &locale.language, id)
        }
        None => locale.custom_daily_theater.resolve_today_skit(
            &locale.serverdata,
            &locale.language,
            Utc::now().timestamp(),
        ),
    };

    let Some(theater) = theater else {
        return Ok((
            json!({
                "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_DAILY_THEATER_OUT_OF_TERM
            }),
            1,
        ));
    };

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    if !model
        .user_daily_theater_by_daily_theater_id
        .contains_key(&theater.daily_theater_id)
    {
        model.user_daily_theater_by_daily_theater_id.insert(
            theater.daily_theater_id,
            UserDailyTheater {
                daily_theater_id: theater.daily_theater_id,
                is_liked: false,
            },
        );
        crate::missions::record_mission_progress(
            locale,
            &mut model,
            MISSION_CLEAR_CONDITION_TYPE_COUNT_READ_DAILY_THEATER,
            1,
        );
        store.save_user_model(user_id, &model, &panels)?;
    }

    Ok((
        json!({
            "daily_theater_detail": {
                "daily_theater_id": theater.daily_theater_id,
                "title": { "dot_under_text": theater.title },
                "detail_text": { "dot_under_text": theater.detail_text },
                "year": theater.year,
                "month": theater.month,
                "day": theater.day
            },
            "user_model_diff": model
        }),
        0,
    ))
}

/// `/dailyTheaterArchive/fetchDailyTheaterArchive` -> `FetchDailyTheaterArchiveResponse`
pub fn handle_fetch_daily_theater_archive(locale: &LocaleContext) -> Value {
    let lang = if locale
        .serverdata
        .daily_theaters
        .contains_key(&locale.language)
    {
        locale.language.as_str()
    } else {
        "en"
    };
    let client_ids = locale
        .masterdata
        .daily_theater_client_ids
        .get(lang)
        .or_else(|| locale.masterdata.daily_theater_client_ids.get("ja"));

    let items = locale
        .custom_daily_theater
        .merged_archive(&locale.serverdata, lang);

    let mut archive_rows: Vec<Value> = Vec::new();
    let mut member_rows: Vec<Value> = Vec::new();
    for dt in items {
        if client_ids.is_some_and(|set| set.contains(&dt.daily_theater_id)) {
            continue;
        }
        archive_rows.push(json!({
            "daily_theater_id": dt.daily_theater_id,
            "year": dt.year,
            "month": dt.month,
            "day": dt.day,
            "title": { "dot_under_text": dt.title },
            "published_at": dt.published_at
        }));
        for &mid in &dt.members {
            member_rows.push(json!({
                "daily_theater_id": dt.daily_theater_id,
                "member_master_id": mid
            }));
        }
    }

    json!({
        "daily_theater_archive_master_rows": archive_rows,
        "daily_theater_archive_member_master_rows": member_rows
    })
}

/// `/notice/fetchNotice` -> `FetchNoticeResponse`
pub fn handle_fetch_notice(store: &UserDataStore) -> Result<Value> {
    let all_notices = store.list_effective_in_game_notices()?;
    let mut notice_lists = KlabDict::new();
    for tab_category in 1..=5 {
        let mut new_arrival_ids: Vec<i32> = Vec::new();
        let notices: Vec<Value> = all_notices
            .iter()
            .filter(|n| {
                (tab_category == 1 && n.show_in_new)
                    || idolfestive_userdata::notice_primary_tab(n.category) == tab_category
            })
            .map(|n| {
                if n.is_new {
                    new_arrival_ids.push(n.notice_id);
                }
                let safe_title = idolfestive_userdata::sanitize_jigbox_text(&n.title);
                json!({
                    "notice_id": n.notice_id,
                    "category": n.category,
                    "is_new": n.is_new,
                    "title": { "dot_under_text": safe_title },
                    "date": n.published_at,
                    "banner_thumbnail": { "v": null }
                })
            })
            .collect();
        let count = notices.len() as i32;
        notice_lists.insert(
            tab_category,
            json!({
                "category": tab_category,
                "new_arrival_ids": new_arrival_ids,
                "current_page": 1,
                "max_page": 1,
                "max_index": count,
                "notices": notices
            }),
        );
    }
    Ok(json!({
        "notice_lists": notice_lists,
        "notice_no_check_at": 2_019_600_000i64
    }))
}

/// `/notice/fetchNoticeDetail` -> `FetchNoticeDetailResponse`
pub fn handle_fetch_notice_detail(store: &UserDataStore, raw_payload: &str) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let notice_id = req
        .get("notice_id")
        .and_then(Value::as_i64)
        .unwrap_or(idolfestive_userdata::RULES_COMMUNITY_NOTICE_ID as i64) as i32;
    let notice = match store.get_in_game_notice(notice_id)? {
        Some(n) => n,
        None => {
            let effective = store.list_effective_in_game_notices()?;
            if let Some(first) = effective.into_iter().next() {
                first
            } else {
                store.get_notice_profile()?.to_in_game_notice()
            }
        }
    };
    let safe_title = idolfestive_userdata::sanitize_jigbox_text(&notice.title);
    let safe_detail = idolfestive_userdata::sanitize_jigbox_text(&notice.detail_text);
    Ok(json!({
        "notice": {
            "notice_id": notice.notice_id,
            "category": notice.category,
            "title": { "dot_under_text": safe_title },
            "detail_text": { "dot_under_text": safe_detail },
            "date": notice.published_at
        }
    }))
}

/// `/dailyTheater/setLike` -> records like flag in `user_daily_theater_by_daily_theater_id`
pub fn handle_daily_theater_set_like(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let tid = req
        .get("daily_theater_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let is_like = req.get("is_like").and_then(Value::as_bool).unwrap_or(true);
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    if tid > 0 {
        model.user_daily_theater_by_daily_theater_id.insert(
            tid,
            UserDailyTheater {
                daily_theater_id: tid,
                is_liked: is_like,
            },
        );
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/infoTrigger/read*` -> clears persisted and in-model triggers so popups do not repeat
pub fn handle_info_trigger_read(
    store: &UserDataStore,
    user_id: i32,
    path: &str,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let trigger_id = req.get("trigger_id").and_then(Value::as_i64);
    let info_trigger_type = req
        .get("info_trigger_type")
        .and_then(Value::as_i64)
        .map(|v| v as i32);

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    match path {
        "/infoTrigger/read" => {
            if let Some(tid) = trigger_id {
                let _ = store.delete_info_trigger_basic(user_id, tid);
                model
                    .user_info_trigger_basic_by_trigger_id
                    .map
                    .shift_remove(&tid);
            } else {
                model.user_info_trigger_basic_by_trigger_id = KlabDict::default();
            }
        }
        "/infoTrigger/readByType" => {
            if let Some(tt) = info_trigger_type {
                let _ = store.delete_info_triggers_basic_by_type(user_id, tt);
            }
            model.user_info_trigger_basic_by_trigger_id = KlabDict::default();
        }
        "/infoTrigger/readEventMarathonResult" => {
            if let Some(tid) = trigger_id {
                let _ = store.delete_info_trigger_basic(user_id, tid);
            } else {
                let _ = store.delete_info_triggers_basic_by_type(
                    user_id,
                    INFO_TRIGGER_TYPE_EVENT_MARATHON_SHOW_RESULT,
                );
            }
        }
        "/infoTrigger/readEventMiningResult" => {
            if let Some(tid) = trigger_id {
                let _ = store.delete_info_trigger_basic(user_id, tid);
            } else {
                let _ = store.delete_info_triggers_basic_by_type(
                    user_id,
                    INFO_TRIGGER_TYPE_EVENT_MINING_SHOW_RESULT,
                );
            }
        }
        "/infoTrigger/readMemberGuildRankingResult" => {
            if let Some(tid) = trigger_id {
                let _ = store.delete_info_trigger_basic(user_id, tid);
            } else {
                let _ = store.delete_info_triggers_basic_by_type(
                    user_id,
                    INFO_TRIGGER_TYPE_MEMBER_GUILD_RANKING_SHOW_RESULT,
                );
            }
        }
        "/infoTrigger/readCardGradeUp" => {
            if let Some(tid) = trigger_id {
                model
                    .user_info_trigger_card_grade_up_by_trigger_id
                    .map
                    .shift_remove(&tid);
            } else {
                model.user_info_trigger_card_grade_up_by_trigger_id = KlabDict::default();
            }
        }
        "/infoTrigger/readMemberGuildSupportItemExpired" => {
            model.user_info_trigger_member_guild_support_item_expired_by_trigger_id =
                KlabDict::default();
        }
        "/infoTrigger/readMemberLoveLevelUp" => {
            if let Some(tid) = trigger_id {
                model
                    .user_info_trigger_member_love_level_up_by_trigger_id
                    .map
                    .shift_remove(&tid);
            } else {
                model.user_info_trigger_member_love_level_up_by_trigger_id = KlabDict::default();
            }
        }
        _ => {}
    }
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

// ============================================================================
// Batch D: Wire-Safe Social, Guild, Tower, Rankings, Events, Challenge, SIF2
// ============================================================================

/// `/challenge/receiveRewardBeginner` -> `ChallengeBeginnerRewardReceiveResponse`
pub fn handle_challenge_receive_reward_beginner(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let challenge_id = req.get("challenge_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let (model, _) = store.load_user_model(user_id)?.context("user not found")?;
    Ok(json!({
        "user_model": model,
        "received_cell_contents": [],
        "received_complete_contents": [],
        "cell_limit_exceeded": false,
        "complete_limit_exceeded": false,
        "challenge_beginner": {
            "challenge_id": challenge_id,
            "cells": []
        },
        "completed_ids": []
    }))
}

/// `/tower/clearedTowerFloor` -> `ClearedTowerFloorResponse`
pub fn handle_tower_cleared_floor(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let tower_id = req.get("tower_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let floor_no = req.get("floor_no").and_then(Value::as_i64).unwrap_or(0) as i32;

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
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
        store.save_user_model(user_id, &model, &panels)?;
    }

    Ok(json!({
        "is_show_unlock_effect": false,
        "user_model_diff": model
    }))
}

/// `/tower/recoveryTowerCardUsed` and `/tower/recoveryTowerCardUsedAll`
pub fn handle_tower_recovery_cards(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (model, _) = store.load_user_model(user_id)?.context("user not found")?;
    Ok(json!({
        "tower_card_used_count_rows": [],
        "user_model_diff": model
    }))
}

/// `/towerRanking/fetchTowerRanking` -> `FetchTowerRankingResponse`
pub fn handle_fetch_tower_ranking() -> Value {
    json!({
        "top_ranking_cells": [],
        "my_ranking_cells": [],
        "friend_ranking_cells": [],
        "ranking_border_info": [],
        "my_order": null
    })
}

/// `/friend/searchUserId` -> `FriendActionResponse` or `FriendActionRecoverableExceptionResponse`
pub fn handle_friend_search_user_id(
    store: &UserDataStore,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let target_uid = req
        .get("user_id")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
        .unwrap_or(0) as i32;

    if target_uid > 0
        && let Ok(Some((target_model, _))) = store.load_user_model(target_uid)
    {
        return Ok((
            json!({
                "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
                "target_player": build_other_user_json(target_uid, &target_model)
            }),
            0,
        ));
    }

    Ok((
        json!({
            "error_key": FRIEND_FAILURE_TYPE_SEARCH_NOT_EXIST,
            "target_player": null
        }),
        1,
    ))
}

/// `/friend/{apply,approve,cancel,refuse,remove}` -> `FriendListResponse`
pub fn handle_friend_list_action() -> Value {
    json!({
        "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
        "friend_view_list": empty_friend_view_list_json()
    })
}

/// `/friend/{applyOtherScene,approveOtherScene,cancelOtherScene,removeOtherScene}` -> `FriendActionResponse`
pub fn handle_friend_other_scene_action() -> Value {
    json!({
        "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
        "target_player": null
    })
}

/// `/memberGuild/joinMemberGuild` -> persists joined channel in `user_member_guild_by_id`
pub fn handle_member_guild_join(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let member_id = req
        .get("member_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32;
    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    model.user_member_guild_by_id.insert(
        1,
        UserMemberGuild {
            member_guild_id: 1,
            member_master_id: member_id,
            ..Default::default()
        },
    );
    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

/// `/memberGuild/fetchMemberGuildTop` -> `FetchMemberGuildTopResponse`
pub fn handle_member_guild_top(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (model, _) = store.load_user_model(user_id)?.context("user not found")?;
    Ok(json!({
        "member_guild_top_status": member_guild_top_status_json(&model),
        "user_model_diff": model
    }))
}

/// `/memberGuild/fetchMemberGuildSelect` -> `FetchMemberGuildSelectResponse`
pub fn handle_member_guild_select() -> Value {
    let now = Utc::now().timestamp();
    json!({
        "previous_member_guild_ranking": {
            "member_guild_id": 1,
            "start_at": now - 604_800,
            "end_at": now,
            "channels": []
        }
    })
}

/// `/memberGuild/fetchMemberGuildRanking` -> `FetchMemberGuildRankingResponse`
pub fn handle_member_guild_ranking() -> Value {
    let year = Utc::now().year();
    json!({
        "member_guild_ranking": member_guild_ranking_json(year),
        "member_guild_user_ranking_list": []
    })
}

/// `/memberGuild/fetchMemberGuildRankingYear` -> `FetchMemberGuildRankingYearResponse`
pub fn handle_member_guild_ranking_year(raw_payload: &str) -> Value {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let year = req
        .get("year")
        .and_then(Value::as_i64)
        .map(|y| y as i32)
        .unwrap_or_else(|| Utc::now().year());
    json!({
        "member_guild_ranking": member_guild_ranking_json(year)
    })
}

/// `/memberGuild/cheerMemberGuild` -> `CheerMemberGuildResponse`
pub fn handle_member_guild_cheer(store: &UserDataStore, user_id: i32) -> Result<Value> {
    let (model, _) = store.load_user_model(user_id)?.context("user not found")?;
    Ok(json!({
        "rewards": [],
        "member_guild_top_status": member_guild_top_status_json(&model),
        "user_model_diff": model
    }))
}

fn love_ranking_member_matches(condition: i32, member_id: i32) -> bool {
    match condition {
        // 1: All
        1 => true,
        // 2: u's, 3: Aqours, 4: Nijigasaki
        2 => (1..=9).contains(&member_id),
        3 => (101..=109).contains(&member_id),
        4 => member_id >= 201,
        // 5..=13: Individual u's members 1..=9
        5..=13 => member_id == (condition - 5 + 1),
        // 14..=22: Individual Aqours members 101..=109
        14..=22 => member_id == (condition - 14 + 101),
        // 23..=34: Individual Nijigasaki members 201..=212
        23..=34 => member_id == (condition - 23 + 201),
        // 35..=44: Subunits (Printemps, BiBi, lily white, CYaRon!, AZALEA, Guilty Kiss, A-ZU-NA, DiverDiva, QU4RTZ, R3BIRTH)
        35 => matches!(member_id, 1 | 3 | 8),
        36 => matches!(member_id, 2 | 6 | 9),
        37 => matches!(member_id, 4 | 5 | 7),
        38 => matches!(member_id, 101 | 105 | 109),
        39 => matches!(member_id, 103 | 104 | 107),
        40 => matches!(member_id, 102 | 106 | 108),
        41 => matches!(member_id, 201 | 203 | 207),
        42 => matches!(member_id, 204 | 205),
        43 => matches!(member_id, 202 | 206 | 208 | 209),
        44 => member_id >= 210,
        _ => true,
    }
}

fn build_ranking_user_json(user_id: i32, model: &UserModel) -> Value {
    let st = &model.user_status;
    let fav_card = model.user_card_by_card_id.get(&st.recommend_card_master_id);
    json!({
        "user_id": user_id,
        "name": st.name,
        "rank": st.rank,
        "favorite_card_master_id": st.recommend_card_master_id,
        "favorite_card_level": fav_card.map(|c| c.level).unwrap_or(1),
        "is_awakening_image": fav_card.map(|c| c.is_awakening_image).unwrap_or(false),
        "is_all_training_activated": fav_card.map(|c| c.is_all_training_activated).unwrap_or(false),
        "emblem_id": st.emblem_id
    })
}

/// `/loveRanking/fetch` -> `FetchLoveRankingResponse`
/// Ranks accounts by total Bond Points for the requested `condition` (All, group,
/// subunit, or individual member) and `love_ranking_type` (1 = All, 2 = Friends).
pub fn handle_fetch_love_ranking(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let ranking_type = req
        .get("love_ranking_type")
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32;
    let condition = req.get("condition").and_then(Value::as_i64).unwrap_or(1) as i32;
    let requested_order = req
        .get("ranking_order")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .filter(|&v| v > 0);

    let mut candidate_ids: Vec<i32> = if ranking_type == 2 {
        // Friends tab: self + persisted friends from `u_friend_status`.
        let mut ids = store.list_friend_user_ids(user_id)?;
        ids.push(user_id);
        ids
    } else {
        let mut ids: Vec<i32> = store
            .list_users(1000)?
            .into_iter()
            .map(|u| u.user_id)
            .collect();
        if !ids.contains(&user_id) {
            ids.push(user_id);
        }
        ids
    };
    candidate_ids.sort_unstable();
    candidate_ids.dedup();

    struct LoveRankRow {
        user_id: i32,
        love_point: i32,
        ranking_user: Value,
    }

    let mut all_rows: Vec<LoveRankRow> = Vec::with_capacity(candidate_ids.len());
    for uid in candidate_ids {
        if let Some((model, _)) = store.load_user_model(uid)? {
            let mut total: i32 = 0;
            for m in model.user_member_by_member_id.map.values().flatten() {
                if love_ranking_member_matches(condition, m.member_master_id) {
                    total = total.saturating_add(m.love_point);
                }
            }
            all_rows.push(LoveRankRow {
                user_id: uid,
                love_point: total,
                ranking_user: build_ranking_user_json(uid, &model),
            });
        }
    }

    // In All ranking, prefer players with > 0 Bond Points for this filter (matching Go),
    // but if nobody has earned Bond Points for that idol yet on a fresh server, keep all
    // accounts so Rank 1 / Own Rank still displays instead of an empty-data error.
    let mut rows: Vec<LoveRankRow> =
        if ranking_type == 1 && all_rows.iter().any(|r| r.love_point > 0) {
            all_rows.into_iter().filter(|r| r.love_point > 0).collect()
        } else {
            all_rows
        };

    rows.sort_by(|a, b| {
        b.love_point
            .cmp(&a.love_point)
            .then_with(|| a.user_id.cmp(&b.user_id))
    });

    // Standard competition ranking (1, 1, 3, ...).
    let mut ranked: Vec<(i32, LoveRankRow)> = Vec::with_capacity(rows.len());
    let mut my_ranking_order: Option<i32> = None;
    for (idx, row) in rows.into_iter().enumerate() {
        let order = if idx == 0 {
            1
        } else if row.love_point == ranked[idx - 1].1.love_point {
            ranked[idx - 1].0
        } else {
            (idx + 1) as i32
        };
        if row.user_id == user_id {
            my_ranking_order = Some(order);
        }
        ranked.push((order, row));
    }

    let anchor_order = requested_order.or(my_ranking_order).unwrap_or(1);
    let first_order = (anchor_order - 124).max(1);
    let start_idx = (first_order - 1) as usize;

    let love_ranking_data: Vec<Value> = if start_idx < ranked.len() {
        ranked[start_idx..]
            .iter()
            .take(250)
            .map(|(order, row)| {
                json!({
                    "ranking_user": row.ranking_user,
                    "order": order,
                    "love_point": row.love_point
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    Ok(json!({
        "love_ranking_data": love_ranking_data,
        "my_ranking_order": my_ranking_order
    }))
}

/// `/sif2DataLink/dataLink` -> `Sif2DataLinkResponse` or `EmptyResponse`
pub fn handle_sif2_data_link(raw_payload: &str) -> Value {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    if req
        .get("is_permission")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        json!({ "pass_word": "" })
    } else {
        json!({})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::{ALL_GAME_RPC_PATHS, dispatch_rpc};
    use idolfestive_core::{DataSourceMode, RegionInitMode, ResolvedPaths, RsaKeys};
    use idolfestive_gamedata::LocaleRegistry;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn load_test_env() -> Option<(Arc<LocaleContext>, RsaKeys)> {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .to_path_buf();
        let paths = ResolvedPaths::resolve(&workspace, None, DataSourceMode::Auto).ok()?;
        let mut versions = HashMap::new();
        versions.insert("gl".to_string(), "c18e802129e1e2f0".to_string());
        let reg =
            LocaleRegistry::load_for(&paths, &versions, false, RegionInitMode::EnOnly).ok()?;
        let rsa = RsaKeys::load(
            &paths.private_key_pem.canonical_path,
            &paths.public_key_pem.canonical_path,
        )
        .ok()?;
        Some((reg.get(Some("en")), rsa))
    }

    #[test]
    fn sealed_batch_a_b_c_d_endpoints_return_expected_go_schemas_and_persist() {
        let Some((locale, rsa)) = load_test_env() else {
            return;
        };
        let cfg = RuntimeConfig::default();
        let db_path =
            std::env::temp_dir().join(format!("test_extended_sealed_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).expect("open userdata");
        let (uid, _) = store
            .create_new_account(&locale, &cfg, None, "TESTPASS1234")
            .expect("create account");
        let backup_dir = std::env::temp_dir();

        // Pick an owned card and real accessory for Batch A & B tests.
        let (model_init, _) = store.load_user_model(uid).unwrap().unwrap();
        let owned_card_id = *model_init
            .user_card_by_card_id
            .iter()
            .next()
            .expect("starter card")
            .0;

        // 1. /trainingTree/gradeUpCard -> increments grade and returns user_model_diff
        let grade_out = dispatch_rpc(
            "/trainingTree/gradeUpCard",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            1,
            &json!({ "card_master_id": owned_card_id, "content_id": 1800 }).to_string(),
        )
        .expect("gradeUpCard");
        assert!(grade_out.body["user_model_diff"].is_object());
        let (m_after_grade, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(
            m_after_grade
                .user_card_by_card_id
                .get(&owned_card_id)
                .map(|c| c.grade),
            Some(1)
        );

        // 2. /member/openMemberLovePanel -> persists unlocked cell IDs and returns member_love_panels
        let panel_out = dispatch_rpc(
            "/member/openMemberLovePanel",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            2,
            &json!({
                "member_id": 1,
                "member_love_panel_id": 1,
                "member_love_panel_cell_ids": [101, 102]
            })
            .to_string(),
        )
        .expect("openMemberLovePanel");
        assert_eq!(
            panel_out.body["member_love_panels"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(panel_out.body["user_model"].is_object());
        let (_, panels_after) = store.load_user_model(uid).unwrap().unwrap();
        assert!(panels_after.iter().any(|p| p.member_id == 1
            && p.member_love_panel_cell_ids.0.contains(&101)
            && p.member_love_panel_cell_ids.0.contains(&102)));

        // 3. /liveMv/saveDeck & /liveMv/start
        let mv_save = dispatch_rpc(
            "/liveMv/saveDeck",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            3,
            &json!({
                "live_master_id": 10001,
                "live_mv_deck_type": LIVE_MV_DECK_TYPE_ORIGINAL,
                "member_master_id_by_pos": [1, 1, 2, 2],
                "suit_master_id_by_pos": [1, 1001],
                "view_status_by_pos": []
            })
            .to_string(),
        )
        .expect("liveMv/saveDeck");
        assert!(mv_save.body["user_model"].is_object());
        let mv_start = dispatch_rpc(
            "/liveMv/start",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            4,
            &json!({ "live_master_id": 10001 }).to_string(),
        )
        .expect("liveMv/start");
        assert!(mv_start.body["uniq_id"].as_i64().unwrap_or(0) > 0);
        assert!(mv_start.body["user_model_diff"].is_object());

        // 4. /lesson/saveDeck, /lesson/executeLesson, /lesson/resultLesson
        let _ = dispatch_rpc(
            "/lesson/saveDeck",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            5,
            &json!({ "deck_id": 1, "card_master_ids": [1, owned_card_id] }).to_string(),
        )
        .expect("lesson/saveDeck");
        let exec_lesson = dispatch_rpc(
            "/lesson/executeLesson",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            6,
            &json!({
                "execute_lesson_ids": [1, 2, 3],
                "consumed_content_ids": [],
                "selected_deck_id": 1,
                "is_three_times": false
            })
            .to_string(),
        )
        .expect("lesson/executeLesson");
        assert!(exec_lesson.body["lesson_menu_actions"].is_array());
        assert!(exec_lesson.body["lesson_drop_rarity_list"].is_array());
        assert!(exec_lesson.body["user_model_diff"].is_object());

        let res_lesson = dispatch_rpc(
            "/lesson/resultLesson",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            7,
            "{}",
        )
        .expect("lesson/resultLesson");
        assert_eq!(res_lesson.body["selected_deck_id"].as_i64(), Some(1));
        let drop_items = res_lesson.body["drop_item_list"].as_array().unwrap();
        assert!(!drop_items.is_empty());
        assert!(drop_items[0]["content_type"].is_i64());
        assert!(drop_items[0]["content_id"].is_i64());
        assert!(drop_items[0]["content_amount"].is_i64());
        assert!(drop_items[0]["drop_rarity"].is_i64());
        assert!(drop_items[0]["is_subscription"].is_boolean());
        let drop_skills = res_lesson.body["drop_skill_list"].as_array().unwrap();
        assert!(!drop_skills.is_empty());
        assert!(drop_skills[0]["position"].is_i64());
        assert!(drop_skills[0]["passive_skill_id"].is_i64());
        assert!(res_lesson.body["user_model_diff"].is_object());

        let skill_done = dispatch_rpc(
            "/lesson/skillEditResult",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            70,
            &json!({ "deck_id": 1, "selected_skill_ids": [owned_card_id, [30000482]] }).to_string(),
        )
        .expect("lesson/skillEditResult");
        assert_eq!(
            skill_done.body["user_model"]["user_status"]["lesson_resume_status"].as_i64(),
            Some(TOP_PRIORITY_PROCESS_STATUS_NONE as i64)
        );

        // 5. Accessories: grant 2 real copies, powerUp, rarityUp, updateIsLock, melt
        let acc_master_id = *locale
            .masterdata
            .accessories
            .iter()
            .find(|(_, a)| a.rarity_up.is_some())
            .or_else(|| locale.masterdata.accessories.iter().next())
            .expect("master accessory")
            .0;
        {
            let (mut m, p) = store.load_user_model(uid).unwrap().unwrap();
            grant_content(
                &store,
                &locale,
                uid,
                &mut m,
                Content {
                    content_type: CONTENT_TYPE_ACCESSORY,
                    content_id: acc_master_id,
                    content_amount: 2,
                },
            )
            .unwrap();
            store.save_user_model(uid, &m, &p).unwrap();
        }
        let acc_ids: Vec<i64> = store
            .load_user_model(uid)
            .unwrap()
            .unwrap()
            .0
            .user_accessory_by_user_accessory_id
            .iter()
            .map(|(&id, _)| id)
            .collect();
        assert!(acc_ids.len() >= 2);

        let pow_out = dispatch_rpc(
            "/accessory/powerUp",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            8,
            &json!({
                "user_accessory_id": acc_ids[0],
                "power_up_user_accessory_ids": [acc_ids[1]],
                "accessory_level_up_items": []
            })
            .to_string(),
        )
        .expect("accessory/powerUp");
        assert_eq!(
            pow_out.body["do_power_up"]["do_grade_up"].as_bool(),
            Some(true)
        );
        assert!(pow_out.body["user_model_diff"].is_object());

        let rar_out = dispatch_rpc(
            "/accessory/rarityUp",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            9,
            &json!({ "user_accessory_id": acc_ids[0] }).to_string(),
        )
        .expect("accessory/rarityUp");
        assert!(rar_out.body["do_rarity_up"].is_object());
        assert!(rar_out.body["user_model_diff"].is_object());

        // 6. Batch C & D smoke sweep across ALL newly sealed endpoints
        let smoke_calls: &[(&str, &str, &str)] = &[
            (
                "/live/updatePlayList",
                r#"{"live_master_id":10001,"group_num":1,"is_set":true}"#,
                "is_success",
            ),
            (
                "/live/recoverDailyLiveMusicPlayable",
                r#"{"live_id":10001}"#,
                "live_daily",
            ),
            (
                "/userProfile/setScoreLive",
                r#"{"live_difficulty_master_id":10001101}"#,
                "live_difficulty_master_id",
            ),
            (
                "/userProfile/setCommboLive",
                r#"{"live_difficulty_master_id":10001101}"#,
                "live_difficulty_master_id",
            ),
            (
                "/itemDetail/fetchItemDetailRelateLiveList",
                "{}",
                "weekday_state",
            ),
            (
                "/card/getOtherUserCard",
                &format!(
                    r#"{{"user_id":{},"card_master_id":{}}}"#,
                    uid, owned_card_id
                ),
                "other_user_card",
            ),
            (
                "/billing/fetchBillingHistory",
                r#"{"history_type":1,"page":1}"#,
                "billing_balance_history_list",
            ),
            ("/billing/updateSubscription", "{}", "billing_state_info"),
            (
                "/emblem/fetchEmblemById",
                r#"{"user_id":1}"#,
                "emblem_is_new_data_list",
            ),
            (
                "/challenge/receiveRewardBeginner",
                r#"{"challenge_id":1,"challenge_cell_id":null}"#,
                "received_cell_contents",
            ),
            (
                "/tower/clearedTowerFloor",
                r#"{"tower_id":1,"floor_no":1}"#,
                "is_show_unlock_effect",
            ),
            (
                "/tower/recoveryTowerCardUsed",
                r#"{"tower_id":1,"card_master_ids":[]}"#,
                "tower_card_used_count_rows",
            ),
            (
                "/tower/recoveryTowerCardUsedAll",
                r#"{"tower_id":1}"#,
                "tower_card_used_count_rows",
            ),
            ("/towerRanking/fetchTowerRanking", "{}", "top_ranking_cells"),
            ("/friend/apply", "{}", "friend_view_list"),
            ("/friend/applyOtherScene", "{}", "error_key"),
            (
                "/memberGuild/fetchMemberGuildTop",
                "{}",
                "member_guild_top_status",
            ),
            (
                "/memberGuild/fetchMemberGuildSelect",
                "{}",
                "previous_member_guild_ranking",
            ),
            (
                "/memberGuild/fetchMemberGuildRanking",
                "{}",
                "member_guild_ranking",
            ),
            (
                "/memberGuild/fetchMemberGuildRankingYear",
                r#"{"year":2026}"#,
                "member_guild_ranking",
            ),
            (
                "/memberGuild/cheerMemberGuild",
                r#"{"cheer_item_amount":1}"#,
                "rewards",
            ),
            (
                "/loveRanking/fetch",
                r#"{"love_ranking_type":1,"condition":1}"#,
                "love_ranking_data",
            ),
            (
                "/voltageRanking/getVoltageRanking",
                r#"{"live_difficulty_id":10001101}"#,
                "voltage_ranking_cells",
            ),
            (
                "/voltageRanking/getVoltageRankingDeck",
                &format!(r#"{{"live_difficulty_id":10001101,"user_id":{}}}"#, uid),
                "deck_detail",
            ),
            (
                "/eventMarathon/fetchEventMarathon",
                r#"{"event_id":1}"#,
                "recoverable_exception_type",
            ),
            (
                "/eventMining/fetchEventMining",
                r#"{"event_id":1}"#,
                "recoverable_exception_type",
            ),
            (
                "/eventMining/likeEventMiningPanel",
                r#"{"event_id":1,"thumbnail_cell_id":1}"#,
                "event_mining_top_cell_state_list",
            ),
            (
                "/sif2DataLink/dataLink",
                r#"{"is_permission":true}"#,
                "pass_word",
            ),
        ];
        for (idx, (path, body, required_key)) in smoke_calls.iter().enumerate() {
            let out = dispatch_rpc(
                path,
                &store,
                &locale,
                &cfg,
                &rsa,
                &backup_dir,
                None,
                Some(uid),
                100 + idx as i32,
                body,
            )
            .unwrap_or_else(|e| panic!("RPC {} failed: {}", path, e));
            assert!(
                out.body.get(*required_key).is_some(),
                "RPC {} missing expected key '{}', got: {}",
                path,
                required_key,
                out.body
            );
        }

        // Verify zero routes in ALL_GAME_RPC_PATHS are missing from dispatch.rs explicit arms.
        let disp_src = include_str!("dispatch.rs");
        let disp_body = disp_src.split("pub fn dispatch_rpc").nth(1).unwrap();
        let mut unmapped = Vec::new();
        for &p in ALL_GAME_RPC_PATHS {
            if p == "/asset/getPackUrl" {
                continue; // handled directly in klab_api.rs
            }
            if !disp_body.contains(&format!("\"{}\"", p)) {
                unmapped.push(p);
            }
        }
        assert!(
            unmapped.is_empty(),
            "All 158 ALL_GAME_RPC_PATHS must be explicitly handled, unmapped: {:?}",
            unmapped
        );

        // Verify Bond Ranking returns real ranked players and honors condition filters.
        {
            let (mut model, panels) = store.load_user_model(uid).unwrap().unwrap();
            if let Some(maki) = model.user_member_by_member_id.get_mut(&6) {
                maki.love_point = 1200;
            }
            store.save_user_model(uid, &model, &panels).unwrap();
        }
        let maki_rank = handle_fetch_love_ranking(
            &store,
            uid,
            r#"{"love_ranking_type":1,"condition":10,"ranking_order":1}"#,
        )
        .unwrap();
        assert_eq!(maki_rank["my_ranking_order"].as_i64(), Some(1));
        let rank_rows = maki_rank["love_ranking_data"].as_array().unwrap();
        assert_eq!(rank_rows.len(), 1);
        assert_eq!(rank_rows[0]["order"].as_i64(), Some(1));
        assert_eq!(rank_rows[0]["love_point"].as_i64(), Some(1200));
        assert_eq!(
            rank_rows[0]["ranking_user"]["user_id"].as_i64(),
            Some(uid as i64)
        );

        // Verify BiBi subunit filter (condition 36 = Eli 2 + Maki 6 + Nico 9) includes Maki's 1200 pts.
        let bibi_rank = handle_fetch_love_ranking(
            &store,
            uid,
            r#"{"love_ranking_type":1,"condition":36,"ranking_order":null}"#,
        )
        .unwrap();
        assert_eq!(
            bibi_rank["love_ranking_data"][0]["love_point"].as_i64(),
            Some(1200)
        );

        // Verify /accessory/melt grants pearls from m_accessory_melt_group AND emits `[id, null]` tombstone.
        let mut melt_model = store.load_user_model(uid).unwrap().unwrap().0;
        let melt_panels = store.load_user_model(uid).unwrap().unwrap().1;
        grant_content(
            &store,
            &locale,
            uid,
            &mut melt_model,
            Content {
                content_type: CONTENT_TYPE_ACCESSORY,
                content_id: 100_331, // Smile Musical Note Brooch UR
                content_amount: 1,
            },
        )
        .unwrap();
        let melted_acc_id = melt_model
            .user_accessory_by_user_accessory_id
            .map
            .iter()
            .find_map(|(&id, acc)| {
                acc.as_ref()
                    .filter(|a| a.accessory_master_id == 100_331)
                    .map(|_| id)
            })
            .expect("granted Smile Brooch UR");
        store
            .save_user_model(uid, &melt_model, &melt_panels)
            .unwrap();

        let melt_res = handle_accessory_melt(
            &store,
            &locale,
            uid,
            &format!(r#"{{"user_accessory_ids":[{}]}}"#, melted_acc_id),
        )
        .unwrap();
        let acc_wire = melt_res["user_model"]["user_accessory_by_user_accessory_id"]
            .as_array()
            .unwrap();
        let has_null_tombstone = acc_wire.chunks(2).any(|pair| {
            pair.len() == 2 && pair[0].as_i64() == Some(melted_acc_id) && pair[1].is_null()
        });
        assert!(
            has_null_tombstone,
            "melted accessory must emit [id, null] tombstone"
        );
        let after_melt = store.load_user_model(uid).unwrap().unwrap().0;
        assert!(
            after_melt
                .user_accessory_by_user_accessory_id
                .get(&melted_acc_id)
                .is_none(),
            "melted accessory must be removed from persisted model"
        );
        assert!(
            after_melt
                .user_accessory_rarity_up_item_by_id
                .get(&10101)
                .map(|p| p.amount)
                .unwrap_or(0)
                > 0,
            "melting Smile UR Brooch must award Smile Pearls (10101)"
        );

        let _ = std::fs::remove_file(&db_path);
    }
}
