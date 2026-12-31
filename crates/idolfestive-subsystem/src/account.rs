use anyhow::{Context, Result};
use chrono::Utc;
use idolfestive_core::crypto::random_key_32;
use idolfestive_core::enums::*;
use idolfestive_core::{KlabArray, KlabList, RsaKeys, RuntimeConfig, SubscriptionMode};
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::*;
use idolfestive_userdata::UserDataStore;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

use crate::content::sync_content_into_model;

pub fn handle_startup(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    rsa: &RsaKeys,
    raw_payload: &str,
) -> Result<StartupResponse> {
    let req: StartupRequest = serde_json::from_str(raw_payload).unwrap_or_default();
    let (user_id, auth) = store.create_new_account(locale, cfg, None, "")?;
    let authorization_key = if req.mask.is_empty() {
        String::new()
    } else {
        rsa.encode_authorization_key(&req.mask, &auth.authorization_key)?
    };
    Ok(StartupResponse {
        user_id,
        authorization_key,
    })
}

pub enum LoginOutcome {
    Success(LoginResponse),
    InvalidAuthCount(InvalidAuthCountResponse),
}

pub fn handle_login(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    rsa: &RsaKeys,
    backup_dir: &Path,
    user_id: i32,
    command_id: i32,
    raw_payload: &str,
) -> Result<LoginOutcome> {
    let req: LoginRequest = serde_json::from_str(raw_payload)
        .context("failed to parse LoginRequest")?;
    let mut auth = store
        .get_auth(user_id)?
        .with_context(|| format!("missing auth data for user {}", user_id))?;

    if auth.authorization_count + 1 != req.auth_count {
        return Ok(LoginOutcome::InvalidAuthCount(InvalidAuthCountResponse {
            authorization_count: auth.authorization_count,
        }));
    }

    auth.authorization_count += 1;
    auth.command_id = command_id;
    auth.session_key = random_key_32();
    auth.prev_session_key = None;
    store.save_auth(&auth)?;

    let (mut model, panels) = store
        .load_user_model(user_id)?
        .with_context(|| format!("missing user model for user {}", user_id))?;

    let now = Utc::now();
    let tz = cfg.parse_timezone().unwrap_or(chrono_tz::Asia::Tokyo);
    let local_now = now.with_timezone(&tz);
    let day_start = idolfestive_core::time_util::begin_of_day(local_now).timestamp();
    if model.user_status.last_login_at < day_start {
        model.user_status.login_days += 1;
    }
    model.user_status.last_login_at = now.timestamp();

    // Hydrate inventory contents into UserModel.
    for ((ct, cid), amt) in store.list_contents(user_id)? {
        sync_content_into_model(&mut model, ct, cid, amt);
    }

    repair_tutorial_deck_and_suit_state(locale, &mut model);
    crate::content::repair_member_love_point_limits(locale, &mut model);
    crate::content::sync_member_bond_unlocks(store, locale, user_id, &mut model);
    reconcile_subscription_on_login(store, cfg, user_id, &mut model, now.timestamp())?;

    store.save_user_model(user_id, &model, &panels)?;

    let session_key_encoded = if req.mask.is_empty() {
        String::new()
    } else {
        rsa.encode_session_key(&req.mask, &auth.session_key)?
    };

    let live_resume = store
        .get_kv(user_id, "live", "active_start_request")?
        .and_then(|v| {
            let diff_id = v.get("live_difficulty_id")?.as_i64()? as i32;
            let deck_id = v.get("deck_id")?.as_i64()? as i32;
            let ld = locale.masterdata.live_difficulties.get(&diff_id)?;
            if ld.unlock_pattern == LIVE_UNLOCK_PATTERN_COOP_ONLY
                || ld.unlock_pattern == LIVE_UNLOCK_PATTERN_TOWER_ONLY
            {
                return None;
            }
            Some(LiveResume {
                live_difficulty_id: diff_id,
                deck_id,
                consumed_lp: ld.consumed_lp,
            })
        });

    let mut soft_cautions: Vec<Caution> = store
        .active_soft_cautions_for_user(user_id)
        .unwrap_or_default()
        .into_iter()
        .map(|b| Caution {
            caution_id: b.ban_id,
            caution_scene: b.caution_scene,
            caution_type: b.caution_type,
            start_at: b.created_at,
            end_at: b.expires_at,
            looked_at: b.looked_at,
            title: LocalizedText::new(b.title.clone()),
            message: LocalizedText::new(b.format_caution_message()),
        })
        .collect();

    if cfg.server_notice_enabled
        && !cfg.server_notice_message.trim().is_empty()
        && cfg.server_notice_version > 0
        && !store
            .has_acknowledged_server_notice(user_id, cfg.server_notice_version)
            .unwrap_or(false)
    {
        let notice_title = if cfg.server_notice_title.trim().is_empty() {
            "Server Notice"
        } else {
            cfg.server_notice_title.trim()
        };
        soft_cautions.push(Caution {
            caution_id: idolfestive_userdata::SERVER_NOTICE_CAUTION_ID_BASE
                + i64::from(cfg.server_notice_version),
            caution_scene: idolfestive_userdata::CAUTION_SCENE_HOME,
            caution_type: idolfestive_userdata::CAUTION_TYPE_WARNING,
            start_at: now.timestamp(),
            end_at: None,
            looked_at: None,
            title: LocalizedText::new(notice_title),
            message: LocalizedText::new(cfg.server_notice_message.trim()),
        });
    }
    let show_home_caution = !soft_cautions.is_empty();

    let mut login_model = model;
    login_model.user_mission_by_mission_id.map.clear();
    login_model.user_daily_mission_by_mission_id.map.clear();
    login_model.user_weekly_mission_by_mission_id.map.clear();

    let resp = LoginResponse {
        session_key: session_key_encoded,
        user_model: login_model,
        is_platform_service_linked: true,
        last_timestamp: now.timestamp_millis(),
        cautions: KlabList::from(soft_cautions),
        show_home_caution,
        live_resume,
        from_eea: false,
        gdpr_consented_info: UserGdprConsentedInfo::default(),
        member_love_panels: KlabArray::from(panels),
        check_maintenance: true,
        repro_info: ReproInfo { group_no: 1 },
    };

    let _ = fs::create_dir_all(backup_dir);
    if let Ok(json_str) = serde_json::to_string(&resp) {
        let _ = fs::write(backup_dir.join(format!("login_{}.json", user_id)), json_str);
    }

    Ok(LoginOutcome::Success(resp))
}

/// Cleans expired or admin-revoked All Stars Pass entries before `/login/login` returns
/// the initial `UserModel`, preserving original Join Date and cumulative months in `SubscriptionHistory`.
fn reconcile_subscription_on_login(
    store: &UserDataStore,
    cfg: &RuntimeConfig,
    user_id: i32,
    model: &mut UserModel,
    now_ts: i64,
) -> Result<()> {
    let history = store.get_subscription_history(user_id).ok().flatten();
    let admin_revoked = history.as_ref().is_some_and(|h| h.admin_revoked);
    if let Some(sub) = model
        .user_subscription_status_by_id
        .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
        .cloned()
    {
        let expired_non_auto = sub.expire_date <= now_ts && !sub.is_auto_renew;
        let expired_in_exchange =
            cfg.subscription_mode == SubscriptionMode::InGameExchange && sub.expire_date <= now_ts;
        if admin_revoked || expired_non_auto || expired_in_exchange {
            let next_hist = if admin_revoked {
                idolfestive_userdata::SubscriptionHistory {
                    start_date: 0,
                    expire_date: 0,
                    continue_count: 0,
                    renewal_count: 0,
                    admin_revoked: true,
                }
            } else {
                idolfestive_userdata::SubscriptionHistory {
                    start_date: if sub.start_date > 0 {
                        sub.start_date
                    } else {
                        history.as_ref().map(|h| h.start_date).unwrap_or(0)
                    },
                    expire_date: sub.expire_date.min(now_ts - 60),
                    continue_count: sub.continue_count,
                    renewal_count: sub.renewal_count,
                    admin_revoked: expired_non_auto,
                }
            };
            let _ = store.save_subscription_history(user_id, &next_hist);
            if admin_revoked {
                let _ = store.delete_kv(user_id, "subscription", "daily_coin_day");
            }
            model
                .user_subscription_status_by_id
                .map
                .shift_remove(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID);
        } else if cfg.subscription_mode == SubscriptionMode::InGameExchange {
            if let Some(entry) = model
                .user_subscription_status_by_id
                .get_mut(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
            {
                entry.subscription_pass_id = user_id as i64;
                entry.is_auto_renew = false;
            }
        }
    }
    Ok(())
}

/// Repairs tutorial accounts created before deck/training-tree mutations were persisted.
/// Unity's `TutorialGuideDeckMemberMarker` crashes if `tutorial_phase` is `SUIT_CHANGE` (15)
/// while `recommend_card_master_id` is absent from Deck 1, or if its training suit is missing.
pub fn repair_tutorial_deck_and_suit_state(locale: &LocaleContext, model: &mut UserModel) {
    let phase = model.user_status.tutorial_phase;
    if phase != TUTORIAL_PHASE_DECK_EDIT && phase != TUTORIAL_PHASE_SUIT_CHANGE {
        return;
    }
    let rec_card_id = model.user_status.recommend_card_master_id;
    if rec_card_id <= 0 {
        return;
    }

    if model
        .user_card_by_card_id
        .get(&rec_card_id)
        .is_some_and(|c| c.training_activated_cell_count > 0)
        && let Some(master_card) = locale.masterdata.cards.get(&rec_card_id)
        && let Some(tree) = locale
            .masterdata
            .training_trees
            .get(&master_card.training_tree_m_id)
    {
        for &suit_id in &tree.suit_m_ids {
            if !model.user_suit_by_suit_id.contains_key(&suit_id) {
                model.user_suit_by_suit_id.insert(
                    suit_id,
                    UserSuit {
                        suit_master_id: suit_id,
                        is_new: true,
                    },
                );
            }
        }
    }

    if phase == TUTORIAL_PHASE_SUIT_CHANGE {
        let in_deck_1 = model.user_live_deck_by_id.get(&1).is_some_and(|d| {
            [
                d.card_master_id_1,
                d.card_master_id_2,
                d.card_master_id_3,
                d.card_master_id_4,
                d.card_master_id_5,
                d.card_master_id_6,
                d.card_master_id_7,
                d.card_master_id_8,
                d.card_master_id_9,
            ]
            .contains(&Some(rec_card_id))
        });
        if !in_deck_1 {
            model.user_status.tutorial_phase = TUTORIAL_PHASE_DECK_EDIT;
        }
    }
}

pub fn empty_user_info_trigger_json() -> Value {
    json!({
        "user_info_trigger_gacha_point_exchange_rows": [],
        "user_info_trigger_expired_gift_box_rows": [],
        "user_info_trigger_event_marathon_show_result_rows": [],
        "user_info_trigger_event_mining_show_result_rows": [],
        "user_info_trigger_event_coop_show_result_rows": [],
        "user_info_trigger_subscription_trial_end_rows": [],
        "user_info_trigger_subscription_end_rows": [],
        "user_info_trigger_member_guild_ranking_show_result_rows": []
    })
}

pub fn build_bootstrap_user_info_trigger_json(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
) -> Value {
    let mut marathon_rows: Vec<Value> = Vec::new();
    let mut mining_rows: Vec<Value> = Vec::new();
    let mut guild_rows: Vec<Value> = Vec::new();

    if let Ok(Some(active)) = store.get_active_event() {
        match active.event_type {
            EVENT_TYPE1_MARATHON => {
                if let Ok(triggers) = store.list_info_triggers_basic(
                    user_id,
                    Some(INFO_TRIGGER_TYPE_EVENT_MARATHON_SHOW_RESULT),
                    Some(active.event_id),
                ) {
                    for t in triggers {
                        marathon_rows.push(json!({
                            "trigger_id": t.trigger_id,
                            "event_marathon_id": active.event_id,
                            "result_at": active.result_at,
                            "end_at": active.end_at
                        }));
                    }
                }
            }
            EVENT_TYPE1_MINING => {
                if let Ok(triggers) = store.list_info_triggers_basic(
                    user_id,
                    Some(INFO_TRIGGER_TYPE_EVENT_MINING_SHOW_RESULT),
                    Some(active.event_id),
                ) {
                    for t in triggers {
                        mining_rows.push(json!({
                            "trigger_id": t.trigger_id,
                            "event_mining_id": active.event_id,
                            "result_at": active.result_at,
                            "end_at": active.end_at
                        }));
                    }
                }
            }
            _ => {}
        }
    }

    if let Ok(triggers) = store.list_info_triggers_basic(
        user_id,
        Some(INFO_TRIGGER_TYPE_MEMBER_GUILD_RANKING_SHOW_RESULT),
        None,
    ) {
        let cycle_secs = locale
            .masterdata
            .member_guild_period
            .as_ref()
            .map(|p| p.one_cycle_secs.max(86_400))
            .unwrap_or(7 * 86_400);
        let now = Utc::now().timestamp();
        for t in triggers {
            let guild_id = t.param_int.unwrap_or(1);
            let end_at = t.limit_at.unwrap_or(now + cycle_secs);
            let result_at = end_at.saturating_sub(cycle_secs);
            guild_rows.push(json!({
                "trigger_id": t.trigger_id,
                "member_guild_id": guild_id,
                "result_at": result_at,
                "end_at": end_at
            }));
        }
    }

    json!({
        "user_info_trigger_gacha_point_exchange_rows": [],
        "user_info_trigger_expired_gift_box_rows": [],
        "user_info_trigger_event_marathon_show_result_rows": marathon_rows,
        "user_info_trigger_event_mining_show_result_rows": mining_rows,
        "user_info_trigger_event_coop_show_result_rows": [],
        "user_info_trigger_subscription_trial_end_rows": [],
        "user_info_trigger_subscription_end_rows": [],
        "user_info_trigger_member_guild_ranking_show_result_rows": guild_rows
    })
}

pub fn default_billing_state_info_json() -> Value {
    json!({
        "age": 20,
        "current_month_purchase_price": 0
    })
}

pub fn default_pickup_info_json() -> Value {
    json!({
        "active_event": null,
        "live_campaign_info": {
            "live_campaign_end_at": null,
            "live_daily_campaign_end_at": null,
            "live_extra_campaign_end_at": null,
            "live_challenge_campaign_end_at": null
        },
        "is_lesson_campaign": false,
        "appeal_gachas": [],
        "is_shop_sale": false,
        "is_sns_coin_sale": false
    })
}

pub fn handle_fetch_bootstrap(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: FetchBootstrapRequest = serde_json::from_str(raw_payload).unwrap_or_default();
    let (mut model, panels) = store
        .load_user_model(user_id)?
        .with_context(|| format!("missing user {}", user_id))?;

    crate::content::repair_member_love_point_limits(locale, &mut model);
    crate::content::sync_member_bond_unlocks(store, locale, user_id, &mut model);
    let _ = store.distribute_active_event_ranking_rewards(locale, false);
    let active_event_id =
        crate::events::current_visible_active_event(store, locale).map(|ev| ev.event_id);
    crate::events::sync_active_event_into_user_model(store, locale, user_id, &mut model);
    let _ = crate::missions::sync_user_missions_with_event(locale, &mut model, active_event_id);

    let now = Utc::now();
    let now_ts = now.timestamp();
    model.user_status.bootstrap_sifid_check_at = now.timestamp_millis();
    if !req.device_token.is_empty() {
        model.user_status.device_token = req.device_token;
    }

    let history = store.get_subscription_history(user_id).ok().flatten();
    let existing_sub = model
        .user_subscription_status_by_id
        .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
        .cloned();
    let mut clear_sub_in_diff = false;

    match cfg.subscription_mode {
        SubscriptionMode::FreeAuto => {
            let legacy_revoked = existing_sub
                .as_ref()
                .is_some_and(|s| s.expire_date <= now_ts && !s.is_auto_renew);
            let admin_revoked =
                history.as_ref().is_some_and(|h| h.admin_revoked) || legacy_revoked;
            if admin_revoked {
                if existing_sub.is_some() {
                    let _ = store.save_subscription_history(
                        user_id,
                        &idolfestive_userdata::SubscriptionHistory {
                            start_date: 0,
                            expire_date: 0,
                            continue_count: 0,
                            renewal_count: 0,
                            admin_revoked: true,
                        },
                    );
                    let _ = store.delete_kv(user_id, "subscription", "daily_coin_day");
                }
                model
                    .user_subscription_status_by_id
                    .map
                    .shift_remove(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID);
                clear_sub_in_diff = true;
            } else {
                let start_date = existing_sub
                    .as_ref()
                    .filter(|s| s.start_date > 0)
                    .map(|s| s.start_date)
                    .or_else(|| {
                        history
                            .as_ref()
                            .filter(|h| h.start_date > 0)
                            .map(|h| h.start_date)
                    })
                    .unwrap_or(now_ts);
                let continue_count = existing_sub
                    .as_ref()
                    .map(|s| s.continue_count.max(1))
                    .or_else(|| history.as_ref().map(|h| h.continue_count.max(1)))
                    .unwrap_or(1);
                let renewal_count = existing_sub
                    .as_ref()
                    .map(|s| s.renewal_count.max(continue_count))
                    .or_else(|| history.as_ref().map(|h| h.renewal_count.max(continue_count)))
                    .unwrap_or(continue_count);
                let expire_date = existing_sub
                    .as_ref()
                    .map(|s| s.expire_date)
                    .filter(|&e| e > now_ts + 86_400)
                    .unwrap_or(now_ts + idolfestive_userdata::ALL_STARS_PASS_MONTH_SECS);
                let sub_status = UserSubscriptionStatus {
                    subscription_master_id: idolfestive_userdata::ALL_STARS_PASS_MASTER_ID,
                    start_date,
                    expire_date,
                    platform_expire_date: expire_date,
                    renewal_count,
                    continue_count,
                    subscription_pass_id: user_id as i64,
                    attach_id: String::new(),
                    is_auto_renew: true,
                    is_done_trial: true,
                };
                model
                    .user_subscription_status_by_id
                    .insert(idolfestive_userdata::ALL_STARS_PASS_MASTER_ID, sub_status);
                let _ = store.save_subscription_history(
                    user_id,
                    &idolfestive_userdata::SubscriptionHistory {
                        start_date,
                        expire_date,
                        continue_count,
                        renewal_count,
                        admin_revoked: false,
                    },
                );
            }
        }
        SubscriptionMode::InGameExchange => {
            if let Some(sub) = existing_sub {
                if sub.expire_date > now_ts {
                    if let Some(entry) = model
                        .user_subscription_status_by_id
                        .get_mut(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
                    {
                        entry.subscription_pass_id = user_id as i64;
                        entry.is_auto_renew = false;
                        if entry.start_date <= 0 {
                            entry.start_date = now_ts;
                        }
                    }
                } else {
                    let _ = store.save_subscription_history(
                        user_id,
                        &idolfestive_userdata::SubscriptionHistory {
                            start_date: sub.start_date,
                            expire_date: sub.expire_date,
                            continue_count: sub.continue_count,
                            renewal_count: sub.renewal_count,
                            admin_revoked: history.as_ref().is_some_and(|h| h.admin_revoked),
                        },
                    );
                    model
                        .user_subscription_status_by_id
                        .map
                        .shift_remove(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID);
                    clear_sub_in_diff = true;
                }
            } else {
                clear_sub_in_diff = true;
            }
        }
    }

    // Credit daily +50 Member Coins once per server calendar day while All Stars Pass is active.
    let pass_active = model
        .user_subscription_status_by_id
        .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
        .is_some_and(|s| s.expire_date > now_ts);
    if pass_active {
        let tz = cfg.parse_timezone().unwrap_or(chrono_tz::Asia::Tokyo);
        let today_key = now.with_timezone(&tz).format("%Y-%m-%d").to_string();
        let last_day = store
            .get_kv(user_id, "subscription", "daily_coin_day")?
            .and_then(|v| v.as_str().map(ToOwned::to_owned));
        if last_day.as_deref() != Some(today_key.as_str()) {
            model.user_status.subscription_coin =
                model.user_status.subscription_coin.saturating_add(50);
            store.set_kv(user_id, "subscription", "daily_coin_day", &json!(today_key))?;
        }
    }

    store.save_user_model(user_id, &model, &panels)?;

    let (challenge_payload, completed_challenge_ids) =
        crate::guild_challenge::build_challenge_beginner_payload(
            store, locale, user_id, &model, &panels,
        )
        .unwrap_or_else(|_| (json!({ "challenge_beginner": { "challenge_id": 0, "cells": [] }, "completed_ids": [] }), Vec::new()));
    let unreceived_challenge_beginner = challenge_payload["challenge_beginner"]["cells"]
        .as_array()
        .map(|cells| {
            cells
                .iter()
                .filter(|c| {
                    let cid = c["cell_id"].as_i64().unwrap_or(0) as i32;
                    let prog = c["progress"].as_i64().unwrap_or(0) as i32;
                    let rec = c["is_reward_received"].as_bool().unwrap_or(false);
                    !rec && locale
                        .masterdata
                        .beginner_challenge_cells
                        .get(&cid)
                        .is_some_and(|mc| prog >= mc.clear_condition_count)
                })
                .count() as i32
        })
        .unwrap_or(0);
    let show_challenge_beginner_button = model.user_status.tutorial_phase
        == TUTORIAL_PHASE_TUTORIAL_END
        && !locale.masterdata.beginner_challenges.is_empty()
        && completed_challenge_ids.len() < locale.masterdata.beginner_challenges.len();
    let is_update_friend = store
        .list_friend_statuses(user_id)
        .map(|list| list.iter().any(|f| f.is_new))
        .unwrap_or(false);

    let mut new_badge = Value::Null;
    let mut login_bonus = Value::Null;
    for &ft in req.bootstrap_fetch_types.as_slice() {
        if ft == BOOTSTRAP_FETCH_TYPE_NEW_BADGE {
            let presents = store.list_presents(user_id).unwrap_or_default();
            let unreceived_mission = crate::missions::count_unreceived_missions(&model);
            // Match Go GetBootstrapNewBadgeResponse: keep `daily_theater_today_id: null`
            // (setting an ID not present in client m_daily_theater_archive_client crashes
            // Unity's native Home bootstrap handler with SIGSEGV).
            new_badge = json!({
                "is_new_main_story": false,
                "unreceived_present_box": presents.len() as i32,
                "is_unreceived_present_box_subscription": false,
                "notice_new_arrivals_ids": [],
                "is_update_friend": is_update_friend,
                "unreceived_mission": unreceived_mission,
                "unreceived_challenge_beginner": unreceived_challenge_beginner,
                "daily_theater_today_id": null
            });
        } else if ft == BOOTSTRAP_FETCH_TYPE_LOGIN_BONUS {
            login_bonus = crate::login_bonus::build_bootstrap_login_bonus(
                store, locale, cfg, user_id, &model,
            )?;
        }
    }

    // Match Go user_mission_finalizer (`SendMissionDetail == false`): do not ship
    // the full mission tables inside bootstrap `user_model_diff`; they are sent on
    // `/mission/fetchMission` and `/mission/receiveReward`.
    let mut bootstrap_model = model;
    if clear_sub_in_diff {
        bootstrap_model
            .user_subscription_status_by_id
            .insert_null(idolfestive_userdata::ALL_STARS_PASS_MASTER_ID);
    }
    bootstrap_model.user_mission_by_mission_id.map.clear();
    bootstrap_model.user_daily_mission_by_mission_id.map.clear();
    bootstrap_model.user_weekly_mission_by_mission_id.map.clear();

    Ok(json!({
        "user_model_diff": bootstrap_model,
        "user_info_trigger": build_bootstrap_user_info_trigger_json(store, locale, user_id),
        "billing_state_info": default_billing_state_info_json(),
        "fetch_bootstrap_banner_response": crate::events::build_bootstrap_banners_json(store, locale),
        "fetch_bootstrap_new_badge_response": new_badge,
        "fetch_bootstrap_pickup_info_response": crate::events::build_pickup_info_json(store, locale),
        "fetch_bootstrap_expired_item_response": null,
        "fetch_bootstrap_login_bonus_response": login_bonus,
        "fetch_bootstrap_notice_response": null,
        "fetch_bootstrap_subscription_response": {
            "continue_rewards": []
        },
        "mission_beginner_master_id": null,
        "show_challenge_beginner_button": show_challenge_beginner_button,
        "challenge_beginner_completed_ids": completed_challenge_ids
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::dispatch_rpc;
    use idolfestive_core::{DataSourceMode, RegionInitMode, ResolvedPaths};
    use idolfestive_gamedata::LocaleRegistry;
    use std::collections::HashMap;
    use std::path::PathBuf;

    #[test]
    fn server_wide_caution_only_notice_shows_once_per_version_and_acknowledges() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let Ok(paths) = ResolvedPaths::resolve(&root, None, DataSourceMode::Auto) else {
            return;
        };
        let versions = HashMap::from([("gl".to_string(), "test-en".to_string())]);
        let Ok(registry) =
            LocaleRegistry::load_for(&paths, &versions, false, RegionInitMode::EnOnly)
        else {
            return;
        };
        let Some(locale) = registry.locales.get("en") else {
            return;
        };
        let Ok(rsa) = RsaKeys::load(
            &paths.private_key_pem.canonical_path,
            &paths.public_key_pem.canonical_path,
        ) else {
            return;
        };

        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory db");
        let mut cfg = RuntimeConfig::default();
        cfg.server_notice_enabled = true;
        cfg.server_notice_version = 1;
        cfg.server_notice_title = "Welcome".to_string();
        cfg.server_notice_message = "Local crash logs stay on this host.".to_string();

        let (uid, _) = store
            .create_new_account(locale, &cfg, Some(605_593_555), "")
            .expect("create account");
        let tmp_backup = std::env::temp_dir().join(format!(
            "idolfestive_notice_test_{}",
            std::process::id()
        ));

        let login1 = handle_login(
            &store,
            locale,
            &cfg,
            &rsa,
            &tmp_backup,
            uid,
            1,
            r#"{"auth_count":1,"mask":""}"#,
        )
        .expect("login 1");
        let LoginOutcome::Success(resp1) = login1 else {
            panic!("expected login success");
        };
        assert!(resp1.show_home_caution);
        assert_eq!(resp1.cautions.as_slice().len(), 1);
        let c = &resp1.cautions.as_slice()[0];
        assert_eq!(c.caution_type, idolfestive_userdata::CAUTION_TYPE_WARNING);
        assert_eq!(c.title.dot_under_text, "Welcome");

        let read_payload = json!({ "caution_id": c.caution_id }).to_string();
        dispatch_rpc(
            "/caution/read",
            &store,
            locale,
            &cfg,
            &rsa,
            &tmp_backup,
            None,
            Some(uid),
            2,
            &read_payload,
        )
        .expect("caution read");

        let login2 = handle_login(
            &store,
            locale,
            &cfg,
            &rsa,
            &tmp_backup,
            uid,
            3,
            r#"{"auth_count":2,"mask":""}"#,
        )
        .expect("login 2");
        let LoginOutcome::Success(resp2) = login2 else {
            panic!("expected login 2 success");
        };
        assert!(!resp2.show_home_caution);
        assert!(resp2.cautions.as_slice().is_empty());

        cfg.server_notice_version = 2;
        let login3 = handle_login(
            &store,
            locale,
            &cfg,
            &rsa,
            &tmp_backup,
            uid,
            4,
            r#"{"auth_count":3,"mask":""}"#,
        )
        .expect("login 3");
        let LoginOutcome::Success(resp3) = login3 else {
            panic!("expected login 3 success");
        };
        assert!(resp3.show_home_caution);
        assert_eq!(resp3.cautions.as_slice().len(), 1);

        let _ = fs::remove_dir_all(&tmp_backup);
    }
}
