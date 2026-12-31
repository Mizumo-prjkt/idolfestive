use anyhow::{Context, Result};
use chrono::Utc;
use idolfestive_core::{RsaKeys, RuntimeConfig};
use idolfestive_gamedata::LocaleContext;
use idolfestive_userdata::UserDataStore;
use serde_json::{Value, json};
use std::path::Path;

use crate::account::{LoginOutcome, handle_fetch_bootstrap, handle_login, handle_startup};
use crate::extended::*;
use crate::gameplay::*;

pub struct DispatchOutput {
    pub body: Value,
    pub response_type: i32,
    pub sign_key_override: Option<Vec<u8>>,
}

/// Canonical list of all 158 signed SIFAS POST RPC paths.
pub const ALL_GAME_RPC_PATHS: &[&str] = &[
    "/accessory/allUnequip",
    "/accessory/melt",
    "/accessory/powerUp",
    "/accessory/rarityUp",
    "/accessory/updateIsLock",
    "/accessory/updateIsNew",
    "/asset/getPackUrl",
    "/billing/fetchBillingHistory",
    "/billing/googlePurchase",
    "/billing/prePurchase",
    "/billing/purchaseSubscriptionTrial",
    "/billing/restoreGoogleSubscription",
    "/billing/saveOperationLog",
    "/billing/saveUserBirth",
    "/billing/updateSubscription",
    "/bootstrap/fetchBootstrap",
    "/bootstrap/getClearedPlatformAchievement",
    "/card/changeFavorite",
    "/card/changeIsAwakeningImage",
    "/card/getOtherUserCard",
    "/card/updateCardNewFlag",
    "/caution/read",
    "/challenge/fetchBeginner",
    "/challenge/receiveRewardBeginner",
    "/communicationMember/fetchCommunicationMemberDetail",
    "/communicationMember/finishUserStoryMember",
    "/communicationMember/finishUserStorySide",
    "/communicationMember/setFavoriteMember",
    "/communicationMember/setTheme",
    "/communicationMember/updateUserCommunicationMemberDetailBadge",
    "/communicationMember/updateUserLiveDifficultyNewFlag",
    "/dailyTheater/fetchDailyTheater",
    "/dailyTheater/setLike",
    "/dailyTheaterArchive/fetchDailyTheaterArchive",
    "/dataLink/fetchDataLinks",
    "/dataLink/fetchGameServiceDataBeforeLogin",
    "/emblem/activateEmblem",
    "/emblem/fetchEmblem",
    "/emblem/fetchEmblemById",
    "/eventMarathon/fetchEventMarathon",
    "/eventMarathon/finishEventStory",
    "/eventMarathonRanking/fetchEventMarathonRanking",
    "/eventMining/fetchEventMining",
    "/eventMining/finishEventMiningStory",
    "/eventMining/likeEventMiningPanel",
    "/eventMiningRanking/fetchEventMiningRanking",
    "/friend/apply",
    "/friend/applyOtherScene",
    "/friend/approve",
    "/friend/approveOtherScene",
    "/friend/cancel",
    "/friend/cancelOtherScene",
    "/friend/fetchFriendList",
    "/friend/refuse",
    "/friend/remove",
    "/friend/removeOtherScene",
    "/friend/searchUserId",
    "/gacha/draw",
    "/gacha/fetchGachaMenu",
    "/gameSettings/updatePushNotificationSettings",
    "/gdpr/updateConsentState",
    "/infoTrigger/read",
    "/infoTrigger/readByType",
    "/infoTrigger/readCardGradeUp",
    "/infoTrigger/readEventMarathonResult",
    "/infoTrigger/readEventMiningResult",
    "/infoTrigger/readMemberGuildRankingResult",
    "/infoTrigger/readMemberGuildSupportItemExpired",
    "/infoTrigger/readMemberLoveLevelUp",
    "/itemDetail/fetchItemDetailRelateLiveList",
    "/lesson/changeDeckNameLessonDeck",
    "/lesson/executeLesson",
    "/lesson/resultLesson",
    "/lesson/saveDeck",
    "/lesson/skillEditResult",
    "/live/fetchLiveMusicSelect",
    "/live/finish",
    "/live/finishTutorial",
    "/live/recoverDailyLiveMusicPlayable",
    "/live/resume",
    "/live/skip",
    "/live/start",
    "/live/surrender",
    "/live/updatePlayList",
    "/liveDeck/changeDeckNameLiveDeck",
    "/liveDeck/fetchLiveDeckSelect",
    "/liveDeck/saveDeck",
    "/liveDeck/saveDeckAll",
    "/liveDeck/saveOverwriteDeck",
    "/liveDeck/saveSuit",
    "/liveMv/saveDeck",
    "/liveMv/start",
    "/livePartners/fetch",
    "/livePartners/setLivePartner",
    "/login/login",
    "/login/startup",
    "/loginBonus/readLoginBonus",
    "/loveRanking/fetch",
    "/member/openMemberLovePanel",
    "/memberGuild/cheerMemberGuild",
    "/memberGuild/fetchMemberGuildRanking",
    "/memberGuild/fetchMemberGuildRankingYear",
    "/memberGuild/fetchMemberGuildSelect",
    "/memberGuild/fetchMemberGuildTop",
    "/memberGuild/joinMemberGuild",
    "/mission/clearMissionNewBadge",
    "/mission/fetchMission",
    "/mission/receiveReward",
    "/navi/saveUserNaviVoice",
    "/navi/tapLovePoint",
    "/notice/fetchNotice",
    "/notice/fetchNoticeDetail",
    "/present/fetch",
    "/present/receive",
    "/referenceBook/saveReferenceBook",
    "/ruleDescription/saveRuleDescription",
    "/sceneTips/saveSceneTipsType",
    "/shop/fetchShopPack",
    "/shop/fetchShopSnsCoin",
    "/shop/fetchShopSubscription",
    "/shop/fetchShopTop",
    "/sif2DataLink/dataLink",
    "/still/fetch",
    "/story/finishStoryLinkage",
    "/story/finishUserStoryMain",
    "/story/saveBrowseStoryMainDigestMovie",
    "/storyEventHistory/finishStory",
    "/storyEventHistory/unlockStory",
    "/subscription/fetchSubscriptionPass",
    "/subscription/readContinueReward",
    "/takeOver/checkTakeOver",
    "/takeOver/setTakeOver",
    "/takeOver/updatePassWord",
    "/terms/agreement",
    "/tower/clearedTowerFloor",
    "/tower/fetchTowerSelect",
    "/tower/fetchTowerTop",
    "/tower/recoveryTowerCardUsed",
    "/tower/recoveryTowerCardUsedAll",
    "/towerRanking/fetchTowerRanking",
    "/trade/executeMultiTrade",
    "/trade/executeTrade",
    "/trade/fetchTrade",
    "/trainingTree/activateTrainingTreeCell",
    "/trainingTree/fetchTrainingTree",
    "/trainingTree/gradeUpCard",
    "/trainingTree/levelUpCard",
    "/tutorial/corePlayableEnd",
    "/tutorial/phaseEnd",
    "/tutorial/timingAdjusterEnd",
    "/tutorial/tutorialSkip",
    "/unlockScene/saveUnlockedScene",
    "/user/addAccessoryBoxLimit",
    "/user/recoverAp",
    "/user/recoverLp",
    "/user/recoverLpSubscription",
    "/userAccountDeletion/checkUserAccountDeleted",
    "/userProfile/fetchProfile",
    "/userProfile/setCommboLive",
    "/userProfile/setProfile",
    "/userProfile/setProfileBirthday",
    "/userProfile/setRecommendCard",
    "/userProfile/setScoreLive",
    "/voltageRanking/getVoltageRanking",
    "/voltageRanking/getVoltageRankingDeck",
];

#[allow(clippy::too_many_arguments)]
pub fn dispatch_rpc(
    path: &str,
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    rsa: &RsaKeys,
    backup_dir: &Path,
    stages_dir: Option<&Path>,
    user_id: Option<i32>,
    command_id: i32,
    raw_payload: &str,
) -> Result<DispatchOutput> {
    if path == "/login/startup" {
        let resp = handle_startup(store, locale, cfg, rsa, raw_payload)?;
        return Ok(DispatchOutput {
            body: serde_json::to_value(resp)?,
            response_type: 0,
            sign_key_override: Some(locale.startup_key.clone()),
        });
    }

    if path == "/dataLink/fetchGameServiceDataBeforeLogin" {
        return Ok(DispatchOutput {
            body: json!({ "data": null }),
            response_type: 0,
            sign_key_override: Some(locale.startup_key.clone()),
        });
    }

    if path == "/takeOver/checkTakeOver" {
        let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
        let take_over_str = req
            .get("take_over_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let pass_word = req.get("pass_word").and_then(Value::as_str).unwrap_or("");
        let mask = req.get("mask").and_then(Value::as_str).unwrap_or("");
        let current_uid = req
            .get("user_id")
            .and_then(Value::as_i64)
            .map(|v| v as i32)
            .or(user_id);

        let mut current_data = json!({
            "user_id": 0,
            "authorization_key": "",
            "name": { "dot_under_text": "" },
            "last_login_at": 0,
            "sns_coin": 0,
            "terms_of_use_version": 0
        });
        if let Some(cur_uid) = current_uid
            && cur_uid > 0
            && let Ok(Some((cur_model, _))) = store.load_user_model(cur_uid)
        {
            let st = &cur_model.user_status;
            current_data = json!({
                "user_id": cur_uid,
                "authorization_key": "",
                "name": st.name,
                "last_login_at": st.last_login_at,
                "sns_coin": st.free_sns_coin + st.apple_sns_coin + st.google_sns_coin,
                "terms_of_use_version": st.terms_of_use_version
            });
        }

        let parsed_uid = if take_over_str.len() <= 9 {
            take_over_str.parse::<i32>().ok().filter(|&id| id >= -1)
        } else {
            None
        };

        let body = match parsed_uid {
            None => json!({
                "is_not_take_over": true,
                "current_data": current_data,
                "linked_data": {
                    "user_id": 0,
                    "authorization_key": "",
                    "name": { "dot_under_text": "" },
                    "last_login_at": 0,
                    "sns_coin": 0,
                    "terms_of_use_version": 0
                }
            }),
            Some(-1) => json!({
                "is_not_take_over": false,
                "current_data": current_data,
                "linked_data": {
                    "user_id": -1,
                    "authorization_key": "",
                    "name": { "dot_under_text": "Recovery" },
                    "last_login_at": Utc::now().timestamp(),
                    "sns_coin": 0,
                    "terms_of_use_version": 4
                }
            }),
            Some(linked_uid) => {
                if let (Ok(Some((linked_model, _))), Ok(Some(linked_auth))) = (
                    store.load_user_model(linked_uid),
                    store.get_auth(linked_uid),
                ) {
                    let pw_ok = store.check_password(linked_uid, pass_word).unwrap_or(false);
                    if !pw_ok {
                        json!({
                            "is_not_take_over": true,
                            "current_data": current_data,
                            "linked_data": {
                                "user_id": 0,
                                "authorization_key": "",
                                "name": { "dot_under_text": "" },
                                "last_login_at": 0,
                                "sns_coin": 0,
                                "terms_of_use_version": 0
                            }
                        })
                    } else {
                        let st = &linked_model.user_status;
                        let auth_key_enc = if mask.is_empty() {
                            String::new()
                        } else {
                            rsa.encode_authorization_key(mask, &linked_auth.authorization_key)
                                .unwrap_or_default()
                        };
                        json!({
                            "is_not_take_over": false,
                            "current_data": current_data,
                            "linked_data": {
                                "user_id": linked_uid,
                                "authorization_key": auth_key_enc,
                                "name": st.name,
                                "last_login_at": st.last_login_at,
                                "sns_coin": st.free_sns_coin + st.apple_sns_coin + st.google_sns_coin,
                                "terms_of_use_version": st.terms_of_use_version
                            }
                        })
                    }
                } else {
                    // Security best practice: return the same negative response for unknown
                    // account IDs as for wrong passwords to prevent ID enumeration and
                    // unauthenticated arbitrary account creation via `/takeOver/*`.
                    json!({
                        "is_not_take_over": true,
                        "current_data": current_data,
                        "linked_data": {
                            "user_id": 0,
                            "authorization_key": "",
                            "name": { "dot_under_text": "" },
                            "last_login_at": 0,
                            "sns_coin": 0,
                            "terms_of_use_version": 0
                        }
                    })
                }
            }
        };

        return Ok(DispatchOutput {
            body,
            response_type: 0,
            sign_key_override: Some(locale.startup_key.clone()),
        });
    }

    if path == "/takeOver/setTakeOver" {
        let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
        let take_over_str = req
            .get("take_over_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let pass_word = req.get("pass_word").and_then(Value::as_str).unwrap_or("");
        let mask = req.get("mask").and_then(Value::as_str).unwrap_or("");
        let linked_uid: i32 = take_over_str
            .parse()
            .with_context(|| format!("invalid take_over_id '{}'", take_over_str))?;

        let data = if linked_uid == -1 {
            json!({
                "user_id": -1,
                "authorization_key": "",
                "name": { "dot_under_text": "Recovery account" },
                "last_login_at": 0,
                "sns_coin": 0,
                "terms_of_use_version": 4
            })
        } else {
            let (mut auth, model) = match (
                store.get_auth(linked_uid)?,
                store.load_user_model(linked_uid)?,
            ) {
                (Some(a), Some((m, _))) => {
                    if !store.check_password(linked_uid, pass_word)? {
                        anyhow::bail!("wrong transfer password for user {}", linked_uid);
                    }
                    (a, m)
                }
                _ => {
                    // Security best practice: refuse to auto-create arbitrary user IDs on
                    // `/takeOver/setTakeOver`; new accounts must go through `/login/startup`
                    // or WebUI/GUI account creation with an explicit transfer password.
                    anyhow::bail!(
                        "account {} does not exist or has no transfer password configured",
                        linked_uid
                    );
                }
            };

            // Rotate session_key so the previous device cleanly drops on its next request.
            auth.session_key = idolfestive_core::crypto::random_key_32();
            auth.prev_session_key = None;
            store.save_auth(&auth)?;

            let auth_key_enc = if mask.is_empty() {
                String::new()
            } else {
                rsa.encode_authorization_key(mask, &auth.authorization_key)?
            };
            let st = &model.user_status;
            json!({
                "user_id": linked_uid,
                "authorization_key": auth_key_enc,
                "name": st.name,
                "last_login_at": st.last_login_at,
                "sns_coin": st.free_sns_coin + st.apple_sns_coin + st.google_sns_coin,
                "terms_of_use_version": st.terms_of_use_version
            })
        };

        return Ok(DispatchOutput {
            body: json!({ "data": data }),
            response_type: 0,
            sign_key_override: Some(locale.startup_key.clone()),
        });
    }

    let uid = user_id.context("endpoint requires authenticated user_id query parameter")?;

    if path == "/login/login" {
        let auth = store.get_auth(uid)?.context("auth missing")?;
        let outcome = handle_login(
            store,
            locale,
            cfg,
            rsa,
            backup_dir,
            uid,
            command_id,
            raw_payload,
        )?;
        return match outcome {
            LoginOutcome::Success(resp) => Ok(DispatchOutput {
                body: serde_json::to_value(resp)?,
                response_type: 0,
                sign_key_override: Some(auth.authorization_key),
            }),
            LoginOutcome::InvalidAuthCount(err_resp) => Ok(DispatchOutput {
                body: serde_json::to_value(err_resp)?,
                response_type: 1,
                sign_key_override: Some(auth.authorization_key),
            }),
        };
    }

    let ok = |body: Value| {
        Ok(DispatchOutput {
            body,
            response_type: 0,
            sign_key_override: None,
        })
    };

    match path {
        "/bootstrap/fetchBootstrap" => ok(handle_fetch_bootstrap(
            store,
            locale,
            cfg,
            uid,
            raw_payload,
        )?),
        "/caution/read" => {
            let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
            if let Some(cid) = req.get("caution_id").and_then(Value::as_i64) {
                if cid >= idolfestive_userdata::SERVER_NOTICE_CAUTION_ID_BASE {
                    let ver = (cid - idolfestive_userdata::SERVER_NOTICE_CAUTION_ID_BASE) as i32;
                    let _ = store.acknowledge_server_notice(uid, ver);
                } else {
                    let _ = store.mark_caution_read(uid, cid);
                }
            }
            ok(json!({}))
        }
        "/bootstrap/getClearedPlatformAchievement" => ok(json!({ "cleared_ids": [] })),
        "/dataLink/fetchDataLinks" => ok(json!({
            "is_platform_linked": false,
            "is_school_idol_festival_id_linked": false,
            "is_take_over_id_linked": true
        })),

        "/tutorial/phaseEnd" => ok(handle_tutorial_phase_end(store, uid)?),
        "/tutorial/tutorialSkip" => ok(handle_tutorial_skip(store, uid)?),
        "/tutorial/corePlayableEnd" => ok(handle_tutorial_core_playable_end(store, uid)?),
        "/tutorial/timingAdjusterEnd" => ok(handle_tutorial_timing_adjuster_end(store, uid)?),

        "/terms/agreement" => {
            let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
            let (mut model, panels) = store.load_user_model(uid)?.context("user not found")?;
            if let Some(v) = req.get("terms_version").and_then(Value::as_i64) {
                model.user_status.terms_of_use_version = v as i32;
                store.save_user_model(uid, &model, &panels)?;
            }
            ok(json!({ "user_model": model }))
        }
        "/gdpr/updateConsentState" => {
            let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
            let (mut model, panels) = store.load_user_model(uid)?.context("user not found")?;
            if let Some(v) = req.get("version").and_then(Value::as_i64) {
                model.user_status.gdpr_version = v as i32;
                store.save_user_model(uid, &model, &panels)?;
            }
            ok(json!({
                "user_model": model,
                "consented_info": {
                    "has_consented_ad_purpose_of_use": true,
                    "has_consented_crash_report": true
                }
            }))
        }

        "/gacha/fetchGachaMenu" => ok(handle_gacha_menu(store, locale, uid)?),
        "/gacha/draw" => ok(handle_gacha_draw(store, locale, cfg, uid, raw_payload)?),

        "/live/fetchLiveMusicSelect" => ok(handle_live_music_select(store, locale, cfg, uid)?),
        "/live/start" => ok(handle_live_start(
            store,
            locale,
            cfg,
            stages_dir,
            uid,
            raw_payload,
        )?),
        "/live/finishTutorial" => ok(handle_live_finish(
            store,
            locale,
            cfg,
            uid,
            true,
            raw_payload,
        )?),
        "/live/finish" => ok(handle_live_finish(
            store,
            locale,
            cfg,
            uid,
            false,
            raw_payload,
        )?),
        "/live/skip" => ok(handle_live_skip(store, locale, cfg, uid, raw_payload)?),
        "/live/surrender" => {
            store.delete_kv(uid, "live", "active_start_request")?;
            store.delete_kv(uid, "live", "active_live")?;
            let (model, _) = store.load_user_model(uid)?.context("user not found")?;
            ok(json!({ "lp_diff": null, "user_model_diff": model }))
        }
        "/live/resume" => ok(handle_live_resume(store, locale, cfg, stages_dir, uid)?),
        "/livePartners/fetch" => ok(crate::social::handle_live_partners_fetch(
            store, locale, uid,
        )?),
        "/liveDeck/fetchLiveDeckSelect" => {
            ok(handle_fetch_live_deck_select(store, uid, raw_payload)?)
        }

        "/navi/tapLovePoint" => ok(handle_navi_tap_love_point(
            store,
            locale,
            cfg,
            uid,
            raw_payload,
        )?),
        "/userProfile/setProfile" => {
            let (body, rtype) = handle_set_profile(store, locale, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/userProfile/setProfileBirthday" => {
            let (body, rtype) = handle_set_profile_birthday(store, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/userProfile/setRecommendCard" => {
            let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
            let (mut model, panels) = store.load_user_model(uid)?.context("user not found")?;
            if let Some(cid) = req.get("card_master_id").and_then(Value::as_i64) {
                model.user_status.recommend_card_master_id = cid as i32;
                store.save_user_model(uid, &model, &panels)?;
            }
            ok(json!({ "user_model": model }))
        }
        "/userProfile/fetchProfile" => ok(handle_fetch_profile(store, locale, uid, raw_payload)?),

        "/present/fetch" => ok(handle_present_fetch(store, uid)?),
        "/present/receive" => ok(handle_present_receive(store, locale, uid, raw_payload)?),

        "/trade/fetchTrade" => ok(handle_trade_fetch(store, locale, cfg, uid)?),
        "/trade/executeTrade" | "/trade/executeMultiTrade" => {
            ok(handle_trade_execute(store, locale, cfg, uid, raw_payload)?)
        }

        "/card/changeFavorite" | "/card/changeIsAwakeningImage" | "/card/updateCardNewFlag" => {
            ok(handle_card_flag_update(store, uid, path, raw_payload)?)
        }

        "/mission/fetchMission" => ok(crate::missions::handle_fetch_mission(store, locale, uid)?),
        "/mission/receiveReward" => ok(crate::missions::handle_receive_mission_reward(
            store,
            locale,
            uid,
            raw_payload,
        )?),
        "/mission/clearMissionNewBadge" => ok(crate::missions::handle_clear_mission_new_badge(
            store,
            locale,
            uid,
            raw_payload,
        )?),

        "/emblem/activateEmblem" => {
            let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
            let (mut model, panels) = store.load_user_model(uid)?.context("user not found")?;
            if let Some(eid) = req.get("emblem_m_id").and_then(Value::as_i64) {
                model.user_status.emblem_id = eid as i32;
                store.save_user_model(uid, &model, &panels)?;
            }
            ok(json!({ "user_model": model }))
        }
        "/communicationMember/setFavoriteMember" => {
            ok(handle_set_favorite_member(store, locale, uid, raw_payload)?)
        }
        "/user/recoverLp" => ok(crate::guild_challenge::handle_recover_lp(
            store,
            locale,
            cfg,
            uid,
            raw_payload,
        )?),
        "/user/recoverLpSubscription" => ok(
            crate::guild_challenge::handle_recover_lp_subscription(store, locale, uid)?,
        ),
        "/user/recoverAp" => {
            let (body, rtype) =
                crate::guild_challenge::handle_recover_ap(store, locale, cfg, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/trainingTree/levelUpCard" => {
            ok(handle_level_up_card(store, locale, cfg, uid, raw_payload)?)
        }
        "/trainingTree/activateTrainingTreeCell" => ok(handle_activate_training_tree_cell(
            store,
            locale,
            cfg,
            uid,
            raw_payload,
        )?),
        "/liveDeck/saveDeck" => ok(handle_live_deck_save_cards(
            store,
            locale,
            uid,
            raw_payload,
        )?),
        "/liveDeck/saveDeckAll" => ok(handle_live_deck_save_all(store, locale, uid, raw_payload)?),
        "/liveDeck/saveSuit" => ok(handle_live_deck_save_suit(store, locale, uid, raw_payload)?),
        "/liveDeck/saveOverwriteDeck" => ok(handle_live_deck_overwrite(store, uid, raw_payload)?),
        "/liveDeck/changeDeckNameLiveDeck" => {
            let (body, rtype) = handle_live_deck_rename(store, locale, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/unlockScene/saveUnlockedScene" => {
            ok(handle_save_unlocked_scene(store, uid, raw_payload)?)
        }
        "/sceneTips/saveSceneTipsType" => ok(handle_save_scene_tips(store, uid, raw_payload)?),
        "/ruleDescription/saveRuleDescription" => {
            ok(handle_save_rule_description(store, uid, raw_payload)?)
        }
        "/referenceBook/saveReferenceBook" => {
            ok(handle_save_reference_book(store, uid, raw_payload)?)
        }
        "/story/finishUserStoryMain" => ok(handle_finish_user_story_main(store, uid, raw_payload)?),
        "/story/finishStoryLinkage" => ok(handle_finish_story_linkage(store, uid, raw_payload)?),
        "/story/saveBrowseStoryMainDigestMovie" => ok(handle_save_browse_story_main_digest_movie(
            store,
            uid,
            raw_payload,
        )?),
        "/communicationMember/finishUserStorySide" => {
            ok(handle_finish_user_story_side(store, uid, raw_payload)?)
        }
        "/communicationMember/finishUserStoryMember" => ok(handle_finish_user_story_member(
            store,
            locale,
            uid,
            raw_payload,
        )?),
        "/storyEventHistory/unlockStory" => ok(handle_story_event_history_unlock(
            store,
            locale,
            cfg,
            uid,
            raw_payload,
        )?),
        "/storyEventHistory/finishStory" => {
            ok(handle_story_event_history_finish(store, uid, raw_payload)?)
        }
        "/still/fetch" => ok(json!({ "new_still_list": [] })),
        "/subscription/fetchSubscriptionPass" => {
            let count = store
                .load_user_model(uid)?
                .and_then(|(m, _)| {
                    m.user_subscription_status_by_id
                        .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
                        .map(|s| s.continue_count)
                })
                .unwrap_or(0);
            ok(json!({ "before_continue_count": count }))
        }

        // Batch A: Training Tree Grade Up, Bond Board, Live MV, Training Camp / Lessons
        "/trainingTree/gradeUpCard" => {
            ok(handle_grade_up_card(store, locale, cfg, uid, raw_payload)?)
        }
        "/member/openMemberLovePanel" => ok(handle_open_member_love_panel(
            store,
            locale,
            uid,
            raw_payload,
        )?),
        "/liveMv/start" => ok(handle_live_mv_start(store, uid)?),
        "/liveMv/saveDeck" => ok(handle_live_mv_save_deck(store, uid, raw_payload)?),
        "/lesson/saveDeck" => ok(handle_lesson_save_deck(store, uid, raw_payload)?),
        "/lesson/changeDeckNameLessonDeck" => {
            let (body, rtype) = handle_lesson_rename_deck(store, locale, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/lesson/executeLesson" => ok(handle_lesson_execute(store, locale, cfg, uid, raw_payload)?),
        "/lesson/resultLesson" => ok(handle_lesson_result(store, uid)?),
        "/lesson/skillEditResult" => ok(handle_lesson_skill_edit_result(store, uid, raw_payload)?),

        // Batch B: Accessories & Box Limit
        "/accessory/powerUp" => ok(handle_accessory_power_up(store, locale, uid, raw_payload)?),
        "/accessory/rarityUp" => ok(handle_accessory_rarity_up(store, locale, uid, raw_payload)?),
        "/accessory/melt" => ok(handle_accessory_melt(store, locale, uid, raw_payload)?),
        "/accessory/allUnequip" => ok(handle_accessory_all_unequip(store, uid, raw_payload)?),
        "/accessory/updateIsLock" => ok(handle_accessory_update_is_lock(store, uid, raw_payload)?),
        "/accessory/updateIsNew" => ok(handle_accessory_update_is_new(store, uid, raw_payload)?),
        "/user/addAccessoryBoxLimit" => ok(handle_add_accessory_box_limit(
            store,
            cfg,
            uid,
            raw_payload,
        )?),

        // Batch C: Playlist, Daily Live, Profile Live, Item Lookup, Billing, Member Theme, Triggers
        "/live/updatePlayList" => ok(handle_live_update_play_list(store, uid, raw_payload)?),
        "/live/recoverDailyLiveMusicPlayable" => ok(handle_recover_daily_live(
            store,
            locale,
            cfg,
            uid,
            raw_payload,
        )?),
        "/userProfile/setScoreLive" => ok(handle_set_profile_live(store, uid, false, raw_payload)?),
        "/userProfile/setCommboLive" => ok(handle_set_profile_live(store, uid, true, raw_payload)?),
        "/itemDetail/fetchItemDetailRelateLiveList" => ok(
            crate::login_bonus::handle_item_detail_relate_live_list(locale, cfg),
        ),
        "/card/getOtherUserCard" => ok(handle_get_other_user_card(store, uid, raw_payload)?),
        "/billing/fetchBillingHistory" => ok(
            crate::billing::handle_fetch_billing_history_for_user(store, uid)?,
        ),
        "/billing/prePurchase" => ok(crate::billing::handle_pre_purchase(cfg, raw_payload)?),
        "/billing/googlePurchase" => ok(crate::billing::handle_google_purchase(
            store,
            rsa,
            uid,
            raw_payload,
        )?),
        "/billing/restoreGoogleSubscription" => ok(
            crate::billing::handle_restore_google_subscription(store, uid)?,
        ),
        "/billing/purchaseSubscriptionTrial" => ok(
            crate::billing::handle_purchase_subscription_trial(store, uid)?,
        ),
        "/billing/saveUserBirth" => ok(crate::billing::handle_save_user_birth()),
        "/billing/updateSubscription" => ok(handle_update_subscription(store, uid)?),
        "/communicationMember/setTheme" => {
            ok(handle_communication_set_theme(store, uid, raw_payload)?)
        }
        "/navi/saveUserNaviVoice" => ok(handle_save_user_navi_voice(store, uid, raw_payload)?),
        "/dailyTheater/setLike" => ok(handle_daily_theater_set_like(store, uid, raw_payload)?),
        "/infoTrigger/read"
        | "/infoTrigger/readByType"
        | "/infoTrigger/readCardGradeUp"
        | "/infoTrigger/readEventMarathonResult"
        | "/infoTrigger/readEventMiningResult"
        | "/infoTrigger/readMemberGuildRankingResult"
        | "/infoTrigger/readMemberGuildSupportItemExpired"
        | "/infoTrigger/readMemberLoveLevelUp" => {
            ok(handle_info_trigger_read(store, uid, path, raw_payload)?)
        }
        "/communicationMember/updateUserCommunicationMemberDetailBadge"
        | "/communicationMember/updateUserLiveDifficultyNewFlag" => {
            let (model, _) = store.load_user_model(uid)?.context("user not found")?;
            ok(json!({ "user_model": model }))
        }
        "/eventMarathon/finishEventStory" => ok(crate::events::handle_finish_event_story(
            store,
            locale,
            uid,
            false,
            raw_payload,
        )?),
        "/eventMining/finishEventMiningStory" => ok(crate::events::handle_finish_event_story(
            store,
            locale,
            uid,
            true,
            raw_payload,
        )?),
        "/livePartners/setLivePartner" => ok(crate::social::handle_live_partners_set(
            store,
            uid,
            raw_payload,
        )?),
        "/loginBonus/readLoginBonus" => {
            ok(crate::login_bonus::handle_read_login_bonus(raw_payload))
        }
        "/gameSettings/updatePushNotificationSettings" => ok(json!({})),

        // Batch D: Challenge, Tower, Friends, Member Guild, Rankings, Events, SIF2 Link
        "/challenge/receiveRewardBeginner" => ok(
            crate::guild_challenge::handle_challenge_receive_reward_beginner(
                store,
                locale,
                uid,
                raw_payload,
            )?,
        ),
        "/tower/clearedTowerFloor" => ok(crate::tower::handle_tower_cleared_floor(
            store,
            uid,
            raw_payload,
        )?),
        "/tower/recoveryTowerCardUsed" => ok(crate::tower::handle_tower_recovery_cards(
            store,
            locale,
            cfg,
            uid,
            raw_payload,
        )?),
        "/tower/recoveryTowerCardUsedAll" => ok(crate::tower::handle_tower_recovery_cards_all(
            store,
            locale,
            uid,
            raw_payload,
        )?),
        "/towerRanking/fetchTowerRanking" => ok(crate::tower::handle_tower_ranking_fetch(
            store,
            uid,
            raw_payload,
        )?),
        "/friend/searchUserId" => {
            let (body, rtype) =
                crate::social::handle_friend_search_user_id(store, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/friend/apply" => {
            let (body, rtype) =
                crate::social::handle_friend_apply(store, locale, uid, raw_payload, false)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/friend/applyOtherScene" => {
            let (body, rtype) =
                crate::social::handle_friend_apply(store, locale, uid, raw_payload, true)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/friend/approve" => {
            let (body, rtype) =
                crate::social::handle_friend_approve(store, locale, uid, raw_payload, false)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/friend/approveOtherScene" => {
            let (body, rtype) =
                crate::social::handle_friend_approve(store, locale, uid, raw_payload, true)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/friend/cancel" => {
            let (body, rtype) =
                crate::social::handle_friend_cancel(store, uid, raw_payload, false)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/friend/cancelOtherScene" => {
            let (body, rtype) = crate::social::handle_friend_cancel(store, uid, raw_payload, true)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/friend/refuse" => ok(crate::social::handle_friend_refuse(
            store,
            uid,
            raw_payload,
        )?),
        "/friend/remove" => ok(crate::social::handle_friend_remove(
            store,
            uid,
            raw_payload,
            false,
        )?),
        "/friend/removeOtherScene" => ok(crate::social::handle_friend_remove(
            store,
            uid,
            raw_payload,
            true,
        )?),
        "/memberGuild/joinMemberGuild" => ok(crate::guild_challenge::handle_member_guild_join(
            store,
            locale,
            uid,
            raw_payload,
        )?),
        "/memberGuild/fetchMemberGuildTop" => ok(crate::guild_challenge::handle_member_guild_top(
            store, locale, uid,
        )?),
        "/memberGuild/fetchMemberGuildSelect" => ok(
            crate::guild_challenge::handle_member_guild_select(store, locale)?,
        ),
        "/memberGuild/fetchMemberGuildRanking" => ok(
            crate::guild_challenge::handle_member_guild_ranking(store, locale, uid)?,
        ),
        "/memberGuild/fetchMemberGuildRankingYear" => ok(
            crate::guild_challenge::handle_member_guild_ranking_year(store, locale, raw_payload)?,
        ),
        "/memberGuild/cheerMemberGuild" => ok(crate::guild_challenge::handle_member_guild_cheer(
            store,
            locale,
            cfg,
            uid,
            raw_payload,
        )?),
        "/loveRanking/fetch" => ok(handle_fetch_love_ranking(store, uid, raw_payload)?),
        "/voltageRanking/getVoltageRanking" => ok(crate::events::handle_get_voltage_ranking(
            store,
            locale,
            raw_payload,
        )?),
        "/voltageRanking/getVoltageRankingDeck" => ok(
            crate::events::handle_get_voltage_ranking_deck(store, locale, uid, raw_payload)?,
        ),
        "/eventMarathon/fetchEventMarathon" => {
            let (body, response_type) =
                crate::events::handle_fetch_event_marathon(store, locale, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type,
                sign_key_override: None,
            })
        }
        "/eventMarathonRanking/fetchEventMarathonRanking" => {
            let (body, response_type) = crate::events::handle_fetch_event_marathon_ranking(
                store,
                locale,
                uid,
                raw_payload,
            )?;
            Ok(DispatchOutput {
                body,
                response_type,
                sign_key_override: None,
            })
        }
        "/eventMining/fetchEventMining" => {
            let (body, response_type) =
                crate::events::handle_fetch_event_mining(store, locale, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type,
                sign_key_override: None,
            })
        }
        "/eventMiningRanking/fetchEventMiningRanking" => {
            let (body, response_type) =
                crate::events::handle_fetch_event_mining_ranking(store, locale, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type,
                sign_key_override: None,
            })
        }
        "/eventMining/likeEventMiningPanel" => ok(crate::events::handle_like_event_mining_panel(
            store,
            uid,
            raw_payload,
        )?),
        "/sif2DataLink/dataLink" => ok(handle_sif2_data_link(raw_payload)),
        "/emblem/fetchEmblem" | "/emblem/fetchEmblemById" => {
            ok(crate::guild_challenge::handle_fetch_emblem(store, uid)?)
        }
        "/userAccountDeletion/checkUserAccountDeleted" => ok(json!({})),
        "/takeOver/updatePassWord" => {
            let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
            if let Some(pw) = req.get("pass_word").and_then(Value::as_str) {
                store.set_password(uid, pw)?;
            }
            ok(json!({ "take_over_id": uid.to_string() }))
        }
        "/friend/fetchFriendList" => ok(crate::social::handle_friend_fetch_list(store, uid)?),
        "/notice/fetchNotice" => ok(handle_fetch_notice(store)?),
        "/notice/fetchNoticeDetail" => ok(handle_fetch_notice_detail(store, raw_payload)?),
        "/communicationMember/fetchCommunicationMemberDetail" => {
            let (_, panels) = store.load_user_model(uid)?.context("user not found")?;
            ok(json!({
                "member_love_panels": panels,
                "weekday_state": crate::login_bonus::weekday_state_json_for(cfg, Utc::now())
            }))
        }
        "/challenge/fetchBeginner" => ok(crate::guild_challenge::handle_challenge_fetch_beginner(
            store, locale, uid,
        )?),
        "/dailyTheater/fetchDailyTheater" => {
            let (body, rtype) = handle_fetch_daily_theater(store, locale, uid, raw_payload)?;
            Ok(DispatchOutput {
                body,
                response_type: rtype,
                sign_key_override: None,
            })
        }
        "/dailyTheaterArchive/fetchDailyTheaterArchive" => {
            ok(handle_fetch_daily_theater_archive(locale))
        }
        "/tower/fetchTowerSelect" => ok(crate::tower::handle_tower_fetch_select(store, uid)?),
        "/tower/fetchTowerTop" => ok(crate::tower::handle_tower_fetch_top(
            store,
            locale,
            uid,
            raw_payload,
        )?),
        "/trainingTree/fetchTrainingTree" => {
            ok(handle_fetch_training_tree(store, uid, raw_payload)?)
        }
        "/shop/fetchShopTop" => ok(handle_fetch_shop_top(cfg)),
        "/shop/fetchShopPack" => ok(crate::billing::handle_fetch_shop_pack(cfg)),
        "/shop/fetchShopSnsCoin" => ok(crate::billing::handle_fetch_shop_sns_coin(cfg)),
        "/shop/fetchShopSubscription" => ok(crate::billing::handle_fetch_shop_subscription(cfg)),
        "/billing/saveOperationLog" => {
            ok(crate::billing::handle_save_operation_log(uid, raw_payload))
        }
        "/subscription/readContinueReward" => ok(json!({})),
        _ => {
            let (model, _) = store.load_user_model(uid)?.context("user not found")?;
            ok(json!({ "user_model_diff": model }))
        }
    }
}
