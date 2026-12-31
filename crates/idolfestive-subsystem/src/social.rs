use anyhow::{Context, Result};
use chrono::Utc;
use idolfestive_core::enums::*;
use idolfestive_core::wire::KlabDict;
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::{MemberLovePanel, UserModel};
use idolfestive_userdata::{
    FRIEND_REQUEST_STATUS_FRIEND, FRIEND_REQUEST_STATUS_NONE, FRIEND_REQUEST_STATUS_REQUESTING,
    UserDataStore, UserFriendStatusRecord,
};
use serde_json::{Value, json};
use std::collections::HashSet;

const LIVE_PARTNER_FRIEND_LIMIT: usize = 50;

pub fn build_other_user_json_for_viewer(
    store: &UserDataStore,
    viewer_uid: i32,
    target_uid: i32,
    target_model: &UserModel,
) -> Value {
    let st = &target_model.user_status;
    let rec_card = target_model
        .user_card_by_card_id
        .get(&st.recommend_card_master_id);
    let fstatus = store
        .get_friend_status(viewer_uid, target_uid)
        .ok()
        .flatten();
    let (request_status, is_request_pending, is_new, friend_approved_at) = match fstatus {
        Some(f) => (
            f.request_status,
            f.is_request_pending,
            f.is_new,
            f.friend_approved_at,
        ),
        None => (FRIEND_REQUEST_STATUS_NONE, false, false, None),
    };
    json!({
        "user_id": target_uid,
        "name": st.name,
        "rank": st.rank,
        "last_played_at": st.last_login_at,
        "recommend_card_master_id": st.recommend_card_master_id,
        "recommend_card_level": rec_card.map(|c| c.level).unwrap_or(1),
        "is_recommend_card_image_awaken": rec_card.map(|c| c.is_awakening_image).unwrap_or(false),
        "is_recommend_card_all_training_activated": rec_card.map(|c| c.is_all_training_activated).unwrap_or(false),
        "emblem_id": st.emblem_id,
        "is_new": is_new,
        "introduction_message": st.message,
        "friend_approved_at": friend_approved_at,
        "request_status": request_status,
        "is_request_pending": is_request_pending
    })
}

pub fn build_other_user_card_json(
    locale: &LocaleContext,
    target_model: &UserModel,
    target_panels: &[MemberLovePanel],
    card_master_id: i32,
) -> Option<Value> {
    let card = target_model.user_card_by_card_id.get(&card_master_id)?;
    let member_id = locale
        .masterdata
        .cards
        .get(&card_master_id)
        .map(|c| c.member_m_id)
        .unwrap_or(1);
    let love_level = target_model
        .user_member_by_member_id
        .get(&member_id)
        .map(|m| m.love_level)
        .unwrap_or(1);
    let member_panels: Vec<&MemberLovePanel> = target_panels
        .iter()
        .filter(|p| p.member_id == member_id)
        .collect();
    let additional_skills: Vec<i32> = [
        card.additional_passive_skill_1_id,
        card.additional_passive_skill_2_id,
        card.additional_passive_skill_3_id,
        card.additional_passive_skill_4_id,
    ]
    .into_iter()
    .filter(|&id| id > 0)
    .collect();
    Some(json!({
        "card_master_id": card.card_master_id,
        "level": card.level,
        "grade": card.grade,
        "love_level": love_level,
        "is_awakening": card.is_awakening,
        "is_awakening_image": card.is_awakening_image,
        "is_all_training_activated": card.is_all_training_activated,
        "active_skill_level": card.active_skill_level,
        "passive_skill_levels": [
            card.passive_skill_a_level,
            card.passive_skill_b_level,
            card.passive_skill_c_level
        ],
        "additional_passive_skill_ids": additional_skills,
        "max_free_passive_skill": card.max_free_passive_skill,
        "training_stamina": card.training_life,
        "training_appeal": card.training_attack,
        "training_technique": card.training_dexterity,
        "member_love_panels": member_panels
    }))
}

fn build_friend_view_list(store: &UserDataStore, viewer_uid: i32) -> Result<Value> {
    let statuses = store.list_friend_statuses(viewer_uid)?;
    let mut friend_list = Vec::new();
    let mut approval_pending_list = Vec::new();
    let mut application_list = Vec::new();

    for st in &statuses {
        if let Some((target_model, _)) = store.load_user_model(st.other_user_id)? {
            let item =
                build_other_user_json_for_viewer(store, viewer_uid, st.other_user_id, &target_model);
            if st.request_status == FRIEND_REQUEST_STATUS_FRIEND {
                friend_list.push(item);
            } else if st.is_request_pending {
                approval_pending_list.push(item);
            } else {
                application_list.push(item);
            }
        }
    }
    store.mark_friends_seen(viewer_uid)?;

    let mut recomend_player_list = Vec::new();
    for rec_uid in store.list_recommended_user_ids(viewer_uid, 20)? {
        if let Some((target_model, _)) = store.load_user_model(rec_uid)? {
            recomend_player_list.push(build_other_user_json_for_viewer(
                store,
                viewer_uid,
                rec_uid,
                &target_model,
            ));
        }
    }

    Ok(json!({
        "friend_list": friend_list,
        "friend_approval_pending_list": approval_pending_list,
        "friend_application_list": application_list,
        "recomend_player_list": recomend_player_list
    }))
}

fn max_friends_for_user(store: &UserDataStore, locale: &LocaleContext, uid: i32) -> i32 {
    let rank = store
        .load_user_model(uid)
        .ok()
        .flatten()
        .map(|(m, _)| m.user_status.rank)
        .unwrap_or(1);
    locale
        .masterdata
        .user_ranks
        .get(&rank)
        .map(|r| r.friend_limit)
        .unwrap_or(50)
        .max(10)
}

fn parse_single_user_id(raw_payload: &str) -> i32 {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    req.get("user_id")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
        .unwrap_or(0) as i32
}

fn parse_user_ids_array(raw_payload: &str) -> Vec<i32> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    if let Some(arr) = req.get("user_ids").and_then(Value::as_array) {
        return arr
            .iter()
            .filter_map(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                    .map(|id| id as i32)
            })
            .filter(|&id| id > 0)
            .collect();
    }
    let single = parse_single_user_id(raw_payload);
    if single > 0 { vec![single] } else { Vec::new() }
}

fn approve_pair(
    store: &UserDataStore,
    locale: &LocaleContext,
    viewer_uid: i32,
    other_uid: i32,
) -> Result<std::result::Result<(), i32>> {
    if viewer_uid == other_uid || !store.user_exists(other_uid)? {
        return Ok(Err(FRIEND_FAILURE_TYPE_APPROVE_NOT_EXIST));
    }
    if store.is_friend(viewer_uid, other_uid)? {
        return Ok(Ok(()));
    }
    if store.count_friends(viewer_uid)? >= max_friends_for_user(store, locale, viewer_uid) {
        return Ok(Err(FRIEND_FAILURE_TYPE_APPROVE_MAX_FRIEND));
    }
    if store.count_friends(other_uid)? >= max_friends_for_user(store, locale, other_uid) {
        return Ok(Err(FRIEND_FAILURE_TYPE_APPROVE_MAX_TARGET_FRIEND));
    }
    let now = Utc::now().timestamp();
    store.upsert_friend_status(&UserFriendStatusRecord {
        user_id: viewer_uid,
        other_user_id: other_uid,
        request_status: FRIEND_REQUEST_STATUS_FRIEND,
        friend_approved_at: Some(now),
        is_request_pending: false,
        is_new: false,
    })?;
    store.upsert_friend_status(&UserFriendStatusRecord {
        user_id: other_uid,
        other_user_id: viewer_uid,
        request_status: FRIEND_REQUEST_STATUS_FRIEND,
        friend_approved_at: Some(now),
        is_request_pending: false,
        is_new: true,
    })?;
    Ok(Ok(()))
}

/// `/friend/fetchFriendList`
pub fn handle_friend_fetch_list(store: &UserDataStore, viewer_uid: i32) -> Result<Value> {
    Ok(json!({
        "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
        "friend_view_list": build_friend_view_list(store, viewer_uid)?
    }))
}

/// `/friend/searchUserId`
pub fn handle_friend_search_user_id(
    store: &UserDataStore,
    viewer_uid: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let target_uid = parse_single_user_id(raw_payload);
    if target_uid > 0
        && target_uid != viewer_uid
        && let Some((target_model, _)) = store.load_user_model(target_uid)?
    {
        return Ok((
            json!({
                "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
                "target_player": build_other_user_json_for_viewer(store, viewer_uid, target_uid, &target_model)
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

/// `/friend/apply` and `/friend/applyOtherScene`
pub fn handle_friend_apply(
    store: &UserDataStore,
    locale: &LocaleContext,
    viewer_uid: i32,
    raw_payload: &str,
    other_scene: bool,
) -> Result<(Value, i32)> {
    let other_uid = parse_single_user_id(raw_payload);
    let err_key = if other_uid <= 0 || other_uid == viewer_uid || !store.user_exists(other_uid)? {
        Some(FRIEND_FAILURE_TYPE_SEARCH_NOT_EXIST)
    } else if store.is_friend(viewer_uid, other_uid)? {
        Some(FRIEND_FAILURE_TYPE_REQUEST_ALREADY_FRIEND)
    } else if store.count_friends(viewer_uid)? >= max_friends_for_user(store, locale, viewer_uid) {
        Some(FRIEND_FAILURE_TYPE_REQUEST_MAX_FRIEND)
    } else if store.count_friends(other_uid)? >= max_friends_for_user(store, locale, other_uid) {
        Some(FRIEND_FAILURE_TYPE_REQUEST_MAX_TARGET_FRIEND)
    } else {
        let max_send = locale
            .masterdata
            .constant_int
            .get(&CONSTANT_INT_FRIEND_APPLICATION_MAX_SEND_COUNT)
            .copied()
            .unwrap_or(50)
            .max(1);
        let max_recv = locale
            .masterdata
            .constant_int
            .get(&CONSTANT_INT_FRIEND_APPLICATION_MAX_RECEIVE_COUNT)
            .copied()
            .unwrap_or(50)
            .max(1);
        if store.count_outgoing_friend_requests(viewer_uid)? >= max_send {
            Some(FRIEND_FAILURE_TYPE_REQUEST_MAX_APPLICATION)
        } else if store.count_incoming_friend_requests(other_uid)? >= max_recv {
            Some(FRIEND_FAILURE_TYPE_REQUEST_MAX_TARGET_APPLICATION)
        } else {
            None
        }
    };

    if let Some(error_key) = err_key {
        let body = if other_scene {
            let target_player = store
                .load_user_model(other_uid)?
                .map(|(m, _)| build_other_user_json_for_viewer(store, viewer_uid, other_uid, &m));
            json!({ "error_key": error_key, "target_player": target_player })
        } else {
            json!({
                "error_key": error_key,
                "friend_view_list": build_friend_view_list(store, viewer_uid)?
            })
        };
        return Ok((body, 1));
    }

    // If the target already sent an incoming request to us, mutual application auto-approves.
    let existing = store.get_friend_status(viewer_uid, other_uid)?;
    if existing.as_ref().is_some_and(|e| e.is_request_pending) {
        if let Err(error_key) = approve_pair(store, locale, viewer_uid, other_uid)? {
            let body = if other_scene {
                json!({ "error_key": error_key, "target_player": null })
            } else {
                json!({
                    "error_key": error_key,
                    "friend_view_list": build_friend_view_list(store, viewer_uid)?
                })
            };
            return Ok((body, 1));
        }
    } else {
        store.upsert_friend_status(&UserFriendStatusRecord {
            user_id: viewer_uid,
            other_user_id: other_uid,
            request_status: FRIEND_REQUEST_STATUS_REQUESTING,
            friend_approved_at: None,
            is_request_pending: false,
            is_new: false,
        })?;
        store.upsert_friend_status(&UserFriendStatusRecord {
            user_id: other_uid,
            other_user_id: viewer_uid,
            request_status: FRIEND_REQUEST_STATUS_REQUESTING,
            friend_approved_at: None,
            is_request_pending: true,
            is_new: true,
        })?;
    }

    if other_scene {
        let target_player = store
            .load_user_model(other_uid)?
            .map(|(m, _)| build_other_user_json_for_viewer(store, viewer_uid, other_uid, &m));
        Ok((
            json!({
                "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
                "target_player": target_player
            }),
            0,
        ))
    } else {
        Ok((
            json!({
                "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
                "friend_view_list": build_friend_view_list(store, viewer_uid)?
            }),
            0,
        ))
    }
}

/// `/friend/approve` and `/friend/approveOtherScene`
pub fn handle_friend_approve(
    store: &UserDataStore,
    locale: &LocaleContext,
    viewer_uid: i32,
    raw_payload: &str,
    other_scene: bool,
) -> Result<(Value, i32)> {
    let target_ids = parse_user_ids_array(raw_payload);
    let mut last_err = None;
    let mut last_uid = 0;
    for other_uid in target_ids {
        last_uid = other_uid;
        if let Err(ek) = approve_pair(store, locale, viewer_uid, other_uid)? {
            last_err = Some(ek);
            if !other_scene {
                break;
            }
        }
    }

    if let Some(error_key) = last_err {
        let body = if other_scene {
            let target_player = store
                .load_user_model(last_uid)?
                .map(|(m, _)| build_other_user_json_for_viewer(store, viewer_uid, last_uid, &m));
            json!({ "error_key": error_key, "target_player": target_player })
        } else {
            json!({
                "error_key": error_key,
                "friend_view_list": build_friend_view_list(store, viewer_uid)?
            })
        };
        return Ok((body, 1));
    }

    if other_scene {
        let target_player = store
            .load_user_model(last_uid)?
            .map(|(m, _)| build_other_user_json_for_viewer(store, viewer_uid, last_uid, &m));
        Ok((
            json!({
                "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
                "target_player": target_player
            }),
            0,
        ))
    } else {
        Ok((
            json!({
                "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
                "friend_view_list": build_friend_view_list(store, viewer_uid)?
            }),
            0,
        ))
    }
}

/// `/friend/cancel` and `/friend/cancelOtherScene`
pub fn handle_friend_cancel(
    store: &UserDataStore,
    viewer_uid: i32,
    raw_payload: &str,
    other_scene: bool,
) -> Result<(Value, i32)> {
    let target_ids = parse_user_ids_array(raw_payload);
    let mut last_uid = 0;
    for other_uid in target_ids {
        last_uid = other_uid;
        if store.is_friend(viewer_uid, other_uid)? {
            let body = if other_scene {
                let target_player = store
                    .load_user_model(other_uid)?
                    .map(|(m, _)| build_other_user_json_for_viewer(store, viewer_uid, other_uid, &m));
                json!({
                    "error_key": FRIEND_FAILURE_TYPE_CANCEL_ALREADY_FRIEND,
                    "target_player": target_player
                })
            } else {
                json!({
                    "error_key": FRIEND_FAILURE_TYPE_CANCEL_ALREADY_FRIEND,
                    "friend_view_list": build_friend_view_list(store, viewer_uid)?
                })
            };
            return Ok((body, 1));
        }
        store.remove_friend_connection(viewer_uid, other_uid)?;
    }

    if other_scene {
        let target_player = store
            .load_user_model(last_uid)?
            .map(|(m, _)| build_other_user_json_for_viewer(store, viewer_uid, last_uid, &m));
        Ok((
            json!({
                "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
                "target_player": target_player
            }),
            0,
        ))
    } else {
        Ok((
            json!({
                "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
                "friend_view_list": build_friend_view_list(store, viewer_uid)?
            }),
            0,
        ))
    }
}

/// `/friend/refuse`
pub fn handle_friend_refuse(
    store: &UserDataStore,
    viewer_uid: i32,
    raw_payload: &str,
) -> Result<Value> {
    for other_uid in parse_user_ids_array(raw_payload) {
        store.remove_friend_connection(viewer_uid, other_uid)?;
    }
    Ok(json!({
        "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
        "friend_view_list": build_friend_view_list(store, viewer_uid)?
    }))
}

/// `/friend/remove` and `/friend/removeOtherScene`
pub fn handle_friend_remove(
    store: &UserDataStore,
    viewer_uid: i32,
    raw_payload: &str,
    other_scene: bool,
) -> Result<Value> {
    let other_uid = parse_single_user_id(raw_payload);
    if other_uid > 0 {
        store.remove_friend_connection(viewer_uid, other_uid)?;
    }
    if other_scene {
        let target_player = store
            .load_user_model(other_uid)?
            .map(|(m, _)| build_other_user_json_for_viewer(store, viewer_uid, other_uid, &m));
        Ok(json!({
            "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
            "target_player": target_player
        }))
    } else {
        Ok(json!({
            "success_type": FRIEND_SUCCESS_TYPE_NO_PROBLEM,
            "friend_view_list": build_friend_view_list(store, viewer_uid)?
        }))
    }
}

/// `/livePartners/setLivePartner` -> persists guest card slot `1..=7`
pub fn handle_live_partners_set(
    store: &UserDataStore,
    viewer_uid: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let category = req
        .get("live_partner_category_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let card_master_id = req
        .get("card_master_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    if (1..=7).contains(&category) && card_master_id > 0 {
        store.set_live_partner_card(viewer_uid, category, card_master_id)?;
    }
    Ok(json!({}))
}

fn build_live_partner_json(
    store: &UserDataStore,
    locale: &LocaleContext,
    viewer_uid: i32,
    partner_uid: i32,
) -> Result<Option<Value>> {
    let Some((model, panels)) = store.load_user_model(partner_uid)? else {
        return Ok(None);
    };
    let configured = store.get_live_partner_cards(partner_uid)?;
    let mut card_by_category: KlabDict<i32, Value> = KlabDict::new();

    // Category 1 = Recommend/All, Categories 2..=7 = Attributes 1..=6 (Smile, Pure, Cool, Active, Natural, Elegant)
    for cat in 1..=7i32 {
        let chosen_cid = configured
            .get(&cat)
            .copied()
            .filter(|cid| model.user_card_by_card_id.contains_key(cid))
            .or_else(|| {
                if cat == 1 && model.user_card_by_card_id.contains_key(&model.user_status.recommend_card_master_id) {
                    Some(model.user_status.recommend_card_master_id)
                } else {
                    let target_attr = cat - 1;
                    model
                        .user_card_by_card_id
                        .map
                        .values()
                        .flatten()
                        .filter(|c| {
                            cat == 1
                                || locale
                                    .masterdata
                                    .cards
                                    .get(&c.card_master_id)
                                    .is_some_and(|mc| mc.card_attribute == target_attr)
                        })
                        .max_by_key(|c| (c.grade, c.level, c.card_master_id))
                        .map(|c| c.card_master_id)
                }
            });
        if let Some(cid) = chosen_cid
            && let Some(card_json) = build_other_user_card_json(locale, &model, &panels, cid)
        {
            card_by_category.insert(cat, card_json);
        }
    }

    let is_friend = partner_uid != viewer_uid && store.is_friend(viewer_uid, partner_uid)?;
    Ok(Some(json!({
        "user_id": partner_uid,
        "name": model.user_status.name,
        "rank": model.user_status.rank,
        "last_login_at": model.user_status.last_login_at,
        "card_by_category": card_by_category,
        "emblem_id": model.user_status.emblem_id,
        "is_friend": is_friend,
        "introduction_message": model.user_status.message
    })))
}

/// `/livePartners/fetch` -> returns friends + self + recommended players with guest cards
pub fn handle_live_partners_fetch(
    store: &UserDataStore,
    locale: &LocaleContext,
    viewer_uid: i32,
) -> Result<Value> {
    let mut partner_ids = store.list_friend_user_ids(viewer_uid)?;
    if !partner_ids.contains(&viewer_uid) {
        partner_ids.push(viewer_uid);
    }
    let friend_count = partner_ids.len() as i32;
    let mut seen: HashSet<i32> = partner_ids.iter().copied().collect();

    if partner_ids.len() < LIVE_PARTNER_FRIEND_LIMIT {
        let needed = (LIVE_PARTNER_FRIEND_LIMIT - partner_ids.len()) as i64;
        for rec_uid in store.list_recommended_user_ids(viewer_uid, needed)? {
            if seen.insert(rec_uid) {
                partner_ids.push(rec_uid);
            }
        }
    }

    let mut live_partners = Vec::new();
    for pid in partner_ids {
        if let Some(p) = build_live_partner_json(store, locale, viewer_uid, pid)? {
            live_partners.push(p);
        }
    }

    Ok(json!({
        "partner_select_state": {
            "live_partners": live_partners,
            "friend_count": friend_count
        }
    }))
}

pub fn ensure_user_exists(store: &UserDataStore, uid: i32) -> Result<()> {
    let _ = store.load_user_model(uid)?.context("user not found")?;
    Ok(())
}
