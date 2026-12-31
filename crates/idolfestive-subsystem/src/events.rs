use crate::content::{grant_content, love_level_from_love_point};
use anyhow::{Context, Result};
use chrono::Utc;
use idolfestive_core::enums::*;
use idolfestive_core::{KlabDict, RuntimeConfig, SubscriptionMode};
use idolfestive_gamedata::{EventMarathonDef, EventMiningDef, LocaleContext};
use idolfestive_protocol::*;
use idolfestive_userdata::{
    ActiveEventConfig, EventMiningMusicScore, UserDataStore, UserEventProgress,
};
use serde_json::{Value, json};
use std::collections::HashSet;

pub const VOLTAGE_RANKING_LIMIT: usize = 50;
const EVENT_RANKING_LIMIT: usize = 100;
pub const EVENT_GACHA_ID_BASE: i32 = 900_000;
pub const ALL_STARS_PASS_GACHA_ID: i32 = 940_001;
pub const ALL_STARS_PASS_TICKET_ID: i32 = 9034;
pub const TRADE_ID_PASS_GOLD: i32 = 1200;
pub const TRADE_PRODUCT_PASS_GOLD: i32 = 1_200_094;
pub const TRADE_ID_PASS_MEMBER_COIN: i32 = 40_001;
pub const TRADE_PRODUCT_PASS_MEMBER_COIN: i32 = 40_001_001;
const STARTER_MARATHON_BOOSTER_AMOUNT: i32 = 10;

/// Verified Unity `SceneId` enum values extracted from stock 3.12.0 `global-metadata.dat`.
const SCENE_ID_GACHA_MENU: i32 = 9;
const SCENE_ID_EVENT_MARATHON_TOP: i32 = 47;
const SCENE_ID_EVENT_MINING_TOP: i32 = 60;

/// Compact transparent Scouting triangle logo overlays used by Home's bottom-right Scouting button
/// (`BootstrapPickupInfo.appeal_gachas`). Matches Go `pickup_info/get_bootstrap_pickup_info.go`.
/// Wide horizontal banners must go in `fetch_bootstrap_banner_response.banners` instead.
const HOME_SCOUTING_APPEAL_LOGOS: &[&str] = &["'/&", "z7j", "Q%T"];

/// Dynamically synthesized time-limited Scouting banner (either auto-generated from the active
/// Live Event's official `is_gacha = 1` cards, All Stars Pass exclusive scouting, or configured by
/// the admin as a Pick-Up / Fes / Party banner).
#[derive(Debug, Clone)]
pub struct DynamicGachaBanner {
    pub gacha_master_id: i32,
    pub banner_asset: String,
    pub featured_ur_ids: Vec<i32>,
    pub featured_sr_ids: Vec<i32>,
    pub ur_rate_pct: u32,
    pub client_gacha: Value,
}

fn build_dynamic_gacha_entry(
    locale: &LocaleContext,
    gacha_master_id: i32,
    title: &str,
    preferred_banner: Option<&str>,
    featured_card_ids: &[i32],
    end_at: i64,
) -> DynamicGachaBanner {
    let assets = &locale.available_assets;
    let banner_asset = assets
        .pick_texture(preferred_banner, &[Some(">!G"), Some("@_c"), Some("/yf")])
        .unwrap_or("/yf")
        .to_string();

    let mut featured_ur_ids = Vec::new();
    let mut featured_sr_ids = Vec::new();
    let mut ordered_cards: Vec<i32> = Vec::new();

    for &cid in featured_card_ids {
        let Some(meta) = locale.masterdata.cards.get(&cid) else {
            continue;
        };
        if meta.card_rarity_type >= 30 {
            if !featured_ur_ids.contains(&cid) {
                featured_ur_ids.push(cid);
            }
        } else if meta.card_rarity_type >= 20 && !featured_sr_ids.contains(&cid) {
            featured_sr_ids.push(cid);
        }
    }
    ordered_cards.extend_from_slice(&featured_ur_ids);
    ordered_cards.extend_from_slice(&featured_sr_ids);
    for &cid in featured_card_ids {
        if !ordered_cards.contains(&cid) && locale.masterdata.cards.contains_key(&cid) {
            ordered_cards.push(cid);
        }
    }

    let mut appeals: Vec<Value> = Vec::new();
    for (idx, &cid) in ordered_cards.iter().enumerate() {
        let Some(meta) = locale.masterdata.cards.get(&cid) else {
            continue;
        };
        // Prefer idolized card art for showcase, and add unidolized slide for primary UR when <= 2 cards.
        let awakened_img = meta.image_asset_path(true);
        if assets.has_texture(awakened_img) {
            appeals.push(json!({
                "card_master_id": cid,
                "appearance_type": 2,
                "main_image_asset": texture_struktur(Some(awakened_img)),
                "sub_image_asset": texture_struktur(None),
                "text_image_asset": texture_struktur(None)
            }));
        }
        if idx == 0 && ordered_cards.len() <= 2 {
            let normal_img = meta.image_asset_path(false);
            if !normal_img.is_empty()
                && normal_img != awakened_img
                && assets.has_texture(normal_img)
            {
                appeals.push(json!({
                    "card_master_id": cid,
                    "appearance_type": 1,
                    "main_image_asset": texture_struktur(Some(normal_img)),
                    "sub_image_asset": texture_struktur(None),
                    "text_image_asset": texture_struktur(None)
                }));
            }
        }
    }

    if appeals.is_empty() {
        let fallback_img = assets
            .pick_texture(Some(&banner_asset), &[Some(":gq"), Some("/yf")])
            .unwrap_or(&banner_asset);
        appeals.push(json!({
            "card_master_id": null,
            "appearance_type": null,
            "main_image_asset": texture_struktur(Some(fallback_img)),
            "sub_image_asset": texture_struktur(None),
            "text_image_asset": texture_struktur(None)
        }));
    }

    let draw_base = gacha_master_id.saturating_mul(10);
    let draws = vec![
        json!({
            "gacha_draw_master_id": draw_base + 1,
            "recover_type": 1,
            "recover_at": null,
            "draw_count": 1,
            "gacha_payment_type": 1,
            "gacha_payment_master_id": 0,
            "gacha_payment_amount": 50,
            "gacha_point_amount": null,
            "description": null,
            "is_bonus": false,
            "bonus_appeal_text": null,
            "retry_count": null,
            "gacha_retry_master_rows": [],
            "daily_limit": null,
            "daily_interval": null,
            "term_limit": null,
            "remain_day_count": null,
            "remain_term_count": null,
            "performance_id": 1,
            "is_subscription": false
        }),
        json!({
            "gacha_draw_master_id": draw_base + 2,
            "recover_type": 1,
            "recover_at": null,
            "draw_count": 10,
            "gacha_payment_type": 1,
            "gacha_payment_master_id": 0,
            "gacha_payment_amount": 500,
            "gacha_point_amount": null,
            "description": localized("1 SR+ Guaranteed | Featured Rate Up"),
            "is_bonus": false,
            "bonus_appeal_text": null,
            "retry_count": null,
            "gacha_retry_master_rows": [],
            "daily_limit": null,
            "daily_interval": null,
            "term_limit": null,
            "remain_day_count": null,
            "remain_term_count": null,
            "performance_id": 1,
            "is_subscription": false
        }),
        json!({
            "gacha_draw_master_id": draw_base + 3,
            "recover_type": 1,
            "recover_at": null,
            "draw_count": 10,
            "gacha_payment_type": 1,
            "gacha_payment_master_id": 0,
            "gacha_payment_amount": 500,
            "gacha_point_amount": null,
            "description": localized("1 UR Guaranteed | Featured Rate Up"),
            "is_bonus": false,
            "bonus_appeal_text": null,
            "retry_count": null,
            "gacha_retry_master_rows": [],
            "daily_limit": null,
            "daily_interval": null,
            "term_limit": null,
            "remain_day_count": null,
            "remain_term_count": null,
            "performance_id": 1,
            "is_subscription": false
        }),
    ];

    let client_gacha = json!({
        "gacha_master_id": gacha_master_id,
        "gacha_type": 1,
        "gacha_draw_type": 1,
        "title": localized(title),
        "banner_image_asset": texture_struktur(Some(&banner_asset)),
        "is_time_limited": true,
        "end_at": end_at,
        "point_master_id": null,
        "point_exchange_expire_at": null,
        "appeal_at": end_at,
        "notice_id": 1000,
        "appeal_view": 1,
        "gacha_appeals": appeals,
        "gacha_draws": draws,
        "gacha_draw_stepup": null
    });

    DynamicGachaBanner {
        gacha_master_id,
        banner_asset,
        featured_ur_ids,
        featured_sr_ids,
        ur_rate_pct: 5,
        client_gacha,
    }
}

/// Builds the exclusive All Stars Pass 7% UR Scouting banner (`gacha_master_id = 940_001`)
/// when the player has an active All Stars Pass or holds an All Stars Pass Scouting Ticket (#9034).
pub fn build_subscription_pass_gacha(
    locale: &LocaleContext,
    model: &UserModel,
) -> Option<DynamicGachaBanner> {
    let now = Utc::now().timestamp();
    let pass_exp = model
        .user_subscription_status_by_id
        .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
        .map(|s| s.expire_date)
        .unwrap_or(0);
    let has_ticket = model
        .user_gacha_ticket_by_ticket_id
        .get(&ALL_STARS_PASS_TICKET_ID)
        .is_some_and(|t| t.normal_amount > 0);
    if pass_exp <= now && !has_ticket {
        return None;
    }

    let assets = &locale.available_assets;
    let banner_asset = assets
        .pick_texture(Some("iSP"), &[Some(">!G"), Some("@_c"), Some("/yf")])
        .unwrap_or("iSP")
        .to_string();

    let mut appeals: Vec<Value> = Vec::new();
    let mut ur_ids: Vec<i32> = locale
        .masterdata
        .cards
        .values()
        .filter(|c| c.card_rarity_type >= 30 && assets.has_texture(c.image_asset_path(true)))
        .map(|c| c.id)
        .collect();
    ur_ids.sort_unstable();
    for &cid in ur_ids.iter().rev().take(3) {
        if let Some(meta) = locale.masterdata.cards.get(&cid) {
            appeals.push(json!({
                "card_master_id": cid,
                "appearance_type": 2,
                "main_image_asset": texture_struktur(Some(meta.image_asset_path(true))),
                "sub_image_asset": texture_struktur(None),
                "text_image_asset": texture_struktur(None)
            }));
        }
    }
    if appeals.is_empty() {
        appeals.push(json!({
            "card_master_id": null,
            "appearance_type": null,
            "main_image_asset": texture_struktur(Some(&banner_asset)),
            "sub_image_asset": texture_struktur(None),
            "text_image_asset": texture_struktur(None)
        }));
    }

    let end_at = pass_exp.max(now + idolfestive_userdata::ALL_STARS_PASS_MONTH_SECS);
    let draw_base = ALL_STARS_PASS_GACHA_ID.saturating_mul(10);
    let draws = vec![
        json!({
            "gacha_draw_master_id": draw_base + 1,
            "recover_type": 1,
            "recover_at": null,
            "draw_count": 1,
            "gacha_payment_type": GACHA_PAYMENT_TYPE_GACHA_TICKET,
            "gacha_payment_master_id": ALL_STARS_PASS_TICKET_ID,
            "gacha_payment_amount": 1,
            "gacha_point_amount": null,
            "description": localized("All Stars Pass Ticket | 7% UR Rate"),
            "is_bonus": false,
            "bonus_appeal_text": null,
            "retry_count": null,
            "gacha_retry_master_rows": [],
            "daily_limit": null,
            "daily_interval": null,
            "term_limit": null,
            "remain_day_count": null,
            "remain_term_count": null,
            "performance_id": 1,
            "is_subscription": true
        }),
        json!({
            "gacha_draw_master_id": draw_base + 2,
            "recover_type": 1,
            "recover_at": null,
            "draw_count": 1,
            "gacha_payment_type": GACHA_PAYMENT_TYPE_SNS_COIN,
            "gacha_payment_master_id": 0,
            "gacha_payment_amount": 50,
            "gacha_point_amount": null,
            "description": localized("All Stars Pass Exclusive | 7% UR Rate"),
            "is_bonus": false,
            "bonus_appeal_text": null,
            "retry_count": null,
            "gacha_retry_master_rows": [],
            "daily_limit": null,
            "daily_interval": null,
            "term_limit": null,
            "remain_day_count": null,
            "remain_term_count": null,
            "performance_id": 1,
            "is_subscription": true
        }),
        json!({
            "gacha_draw_master_id": draw_base + 3,
            "recover_type": 1,
            "recover_at": null,
            "draw_count": 10,
            "gacha_payment_type": GACHA_PAYMENT_TYPE_SNS_COIN,
            "gacha_payment_master_id": 0,
            "gacha_payment_amount": 500,
            "gacha_point_amount": null,
            "description": localized("1 UR Guaranteed | 7% UR Rate"),
            "is_bonus": false,
            "bonus_appeal_text": null,
            "retry_count": null,
            "gacha_retry_master_rows": [],
            "daily_limit": null,
            "daily_interval": null,
            "term_limit": null,
            "remain_day_count": null,
            "remain_term_count": null,
            "performance_id": 1,
            "is_subscription": true
        }),
    ];

    let client_gacha = json!({
        "gacha_master_id": ALL_STARS_PASS_GACHA_ID,
        "gacha_type": 1,
        "gacha_draw_type": 1,
        "title": localized("All Stars Pass 7% UR Scouting"),
        "banner_image_asset": texture_struktur(Some(&banner_asset)),
        "is_time_limited": true,
        "end_at": end_at,
        "point_master_id": null,
        "point_exchange_expire_at": null,
        "appeal_at": end_at,
        "notice_id": 1000,
        "appeal_view": 1,
        "gacha_appeals": appeals,
        "gacha_draws": draws,
        "gacha_draw_stepup": null
    });

    Some(DynamicGachaBanner {
        gacha_master_id: ALL_STARS_PASS_GACHA_ID,
        banner_asset,
        featured_ur_ids: Vec::new(),
        featured_sr_ids: Vec::new(),
        ur_rate_pct: 7,
        client_gacha,
    })
}

/// Returns all currently active time-limited Scouting banners:
/// 1. Auto-generated Event Pick-Up Scouting for the live Marathon/Mining event (when enabled).
/// 2. Admin-configured Pick-Up, All-Stars Festival, and Party limited banners.
pub fn active_dynamic_gachas(
    store: &UserDataStore,
    locale: &LocaleContext,
) -> Vec<DynamicGachaBanner> {
    let now = Utc::now().timestamp();
    let mut out = Vec::new();

    if let Some(active) = current_visible_active_event(store, locale)
        && active.enable_event_gacha
        && active.is_playable_at(now)
    {
        let featured_ids: Vec<i32> = match active.event_type {
            EVENT_TYPE1_MARATHON => locale
                .serverdata
                .events
                .marathons
                .get(&active.event_id)
                .map(|m| {
                    m.bonus_popup_order_cards
                        .iter()
                        .filter(|b| b.is_gacha)
                        .map(|b| b.card_matser_id)
                        .collect()
                })
                .unwrap_or_default(),
            EVENT_TYPE1_MINING => locale
                .serverdata
                .events
                .minings
                .get(&active.event_id)
                .map(|m| {
                    m.bonus_popup_order_cards
                        .iter()
                        .filter(|b| b.is_gacha)
                        .map(|b| b.card_matser_id)
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };

        if !featured_ids.is_empty() {
            let ev_name = locale.serverdata.events.event_name(
                active.event_id,
                &locale.language,
                &locale.dictionary,
            );
            let title = format!("{} Scouting", ev_name);
            let banner_opt = event_banner_fallback(locale, active.event_id);
            out.push(build_dynamic_gacha_entry(
                locale,
                EVENT_GACHA_ID_BASE + active.event_id,
                &title,
                banner_opt,
                &featured_ids,
                active.expired_at,
            ));
        }
    }

    if let Ok(customs) = store.list_custom_gacha_banners() {
        for banner in customs {
            if !banner.is_active_at(now) || banner.featured_card_ids.is_empty() {
                continue;
            }
            out.push(build_dynamic_gacha_entry(
                locale,
                banner.gacha_master_id,
                &banner.title,
                Some(banner.banner_image_asset.as_str()),
                &banner.featured_card_ids,
                banner.end_at,
            ));
        }
    }

    out
}

const MARATHON_STORY_POINTS: [i32; 8] = [-1, 0, 1000, 3000, 6000, 10000, 16000, 21000];
const MINING_STORY_POINTS: [i32; 8] = [-1, 0, 1500, 5000, 10000, 15500, 21500, 27500];

const EVENT_RANKING_UPPER_RANKS: [i32; 16] = [
    1, 51, 101, 301, 501, 1001, 2001, 3001, 4001, 5001, 6001, 7001, 8001, 9001, 10001, 0,
];

fn texture_struktur(v: Option<&str>) -> Value {
    json!({ "v": v })
}

fn sound_struktur(v: Option<&str>) -> Value {
    json!({ "v": v })
}

fn movie_struktur(v: &str) -> Value {
    json!({ "v": v })
}

fn adv_script_struktur(v: &str) -> Value {
    json!({ "v": v })
}

fn localized(s: &str) -> Value {
    json!({ "dot_under_text": s })
}

fn content_json(content_type: i32, content_id: i32, content_amount: i32) -> Value {
    json!({
        "content_type": content_type,
        "content_id": content_id,
        "content_amount": content_amount
    })
}

/// Shared avatar summary matching Go `VoltageRankingUser`, `EventMarathonRankingUser`,
/// and `EventMiningRankingUser`.
pub fn build_ranking_avatar_user_json(uid: i32, model: &UserModel) -> Value {
    let st = &model.user_status;
    let rec_cid = st.recommend_card_master_id;
    let rec_card = model
        .user_card_by_card_id
        .get(&rec_cid)
        .or_else(|| model.user_card_by_card_id.map.values().flatten().next());
    let card_id = rec_card.map(|c| c.card_master_id).unwrap_or(rec_cid);
    json!({
        "user_id": uid,
        "user_name": st.name,
        "user_rank": st.rank.max(1),
        "card_master_id": card_id,
        "level": rec_card.map(|c| c.level).unwrap_or(1),
        "is_awakening": rec_card.map(|c| c.is_awakening_image).unwrap_or(false),
        "is_all_training_activated": rec_card.map(|c| c.is_all_training_activated).unwrap_or(false),
        "emblem_master_id": st.emblem_id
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

fn deck_card_slots(deck: &UserLiveDeck) -> [Option<i32>; 9] {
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

fn deck_suit_slots(deck: &UserLiveDeck) -> [Option<i32>; 9] {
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

fn build_other_user_accessory_json(acc: &UserAccessory) -> Value {
    json!({
        "user_accessory_id": acc.user_accessory_id,
        "accessory_master_id": acc.accessory_master_id,
        "level": acc.level,
        "grade": acc.grade,
        "attribute": acc.attribute,
        "passive_skill_1_id": acc.passive_skill_1_id,
        "passive_skill_1_level": acc.passive_skill_1_level,
        "passive_skill_2_id": acc.passive_skill_2_id,
        "passive_skill_2_level": acc.passive_skill_2_level
    })
}

/// Builds an exact Go-compatible `OtherUserDeckDetail` snapshot for Song Ranking.
pub fn build_other_user_deck_detail_json(
    locale: &LocaleContext,
    model: &UserModel,
    panels: &[MemberLovePanel],
    deck_id: i32,
) -> Value {
    let deck = model
        .user_live_deck_by_id
        .get(&deck_id)
        .or_else(|| {
            model
                .user_live_deck_by_id
                .get(&model.user_status.latest_live_deck_id)
        })
        .or_else(|| model.user_live_deck_by_id.map.values().flatten().next());

    let Some(deck) = deck else {
        return json!({
            "deck": {
                "id": deck_id,
                "name": localized("Show Formation"),
                "parties": [],
                "cards": [],
                "card_ids": [],
                "suit_master_ids": []
            },
            "member_love_levels": []
        });
    };

    let mut parties_vec: Vec<&UserLiveParty> = model
        .user_live_party_by_id
        .map
        .values()
        .flatten()
        .filter(|p| p.user_live_deck_id == deck.user_live_deck_id)
        .collect();
    parties_vec.sort_by_key(|p| p.party_id);

    let mut parties_json = Vec::new();
    for party in parties_vec {
        let mut p_cards = Vec::new();
        for cid in [
            party.card_master_id_1,
            party.card_master_id_2,
            party.card_master_id_3,
        ]
        .into_iter()
        .flatten()
        {
            p_cards.push(cid);
        }
        let mut p_accs = Vec::new();
        for aid in [
            party.user_accessory_id_1,
            party.user_accessory_id_2,
            party.user_accessory_id_3,
        ]
        .into_iter()
        .flatten()
        {
            if let Some(acc) = model.user_accessory_by_user_accessory_id.get(&aid) {
                p_accs.push(build_other_user_accessory_json(acc));
            }
        }
        parties_json.push(json!({
            "id": party.party_id,
            "card_ids": p_cards,
            "accessories": p_accs
        }));
    }

    let card_slots = deck_card_slots(deck);
    let suit_slots = deck_suit_slots(deck);
    let mut cards_json = Vec::new();
    let mut card_ids = Vec::new();
    let mut suit_master_ids = Vec::new();
    let mut member_love_levels: KlabDict<i32, i32> = KlabDict::new();

    for idx in 0..9 {
        let Some(card_id) = card_slots[idx] else {
            continue;
        };
        let suit_id = suit_slots[idx].unwrap_or(0);
        let member_id = locale
            .masterdata
            .cards
            .get(&card_id)
            .map(|c| c.member_m_id)
            .unwrap_or(1);
        let love_level = model
            .user_member_by_member_id
            .get(&member_id)
            .map(|m| love_level_from_love_point(locale, m.love_point).max(1))
            .unwrap_or(1);
        if !member_love_levels.contains_key(&member_id) {
            member_love_levels.insert(member_id, love_level);
        }

        let card = model
            .user_card_by_card_id
            .get(&card_id)
            .cloned()
            .unwrap_or(UserCard {
                card_master_id: card_id,
                level: 1,
                active_skill_level: 1,
                passive_skill_a_level: 1,
                passive_skill_b_level: 1,
                ..Default::default()
            });

        let mut add_skills = Vec::with_capacity(9);
        let raw_slots = [
            card.additional_passive_skill_1_id,
            card.additional_passive_skill_2_id,
            card.additional_passive_skill_3_id,
            card.additional_passive_skill_4_id,
        ];
        let unlocked = (card.max_free_passive_skill.clamp(0, 4)) as usize;
        for &s in raw_slots.iter().take(unlocked) {
            add_skills.push(s);
        }
        // Match official SIFAS / Go server behavior: pad to 9 entries with 0.
        while add_skills.len() < 9 {
            add_skills.push(0);
        }

        let member_panels: Vec<&MemberLovePanel> =
            panels.iter().filter(|p| p.member_id == member_id).collect();

        cards_json.push(json!({
            "card_master_id": card.card_master_id,
            "level": card.level.max(1),
            "grade": card.grade,
            "love_level": love_level,
            "is_awakening": card.is_awakening,
            "is_awakening_image": card.is_awakening_image,
            "is_all_training_activated": card.is_all_training_activated,
            "active_skill_level": card.active_skill_level.max(1),
            "passive_skill_levels": [card.passive_skill_a_level.max(1), card.passive_skill_b_level.max(1)],
            "additional_passive_skill_ids": add_skills,
            "max_free_passive_skill": card.max_free_passive_skill,
            "training_stamina": card.training_life,
            "training_appeal": card.training_attack,
            "training_technique": card.training_dexterity,
            "member_love_panels": member_panels
        }));
        card_ids.push(card_id);
        suit_master_ids.push(suit_id);
    }

    json!({
        "deck": {
            "id": deck.user_live_deck_id,
            "name": deck.name,
            "parties": parties_json,
            "cards": cards_json,
            "card_ids": card_ids,
            "suit_master_ids": suit_master_ids
        },
        "member_love_levels": member_love_levels
    })
}

/// Records a manual Live Show clear into `u_voltage_ranking` when it improves the user's score.
pub fn record_voltage_ranking_if_best(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &UserModel,
    panels: &[MemberLovePanel],
    live_difficulty_id: i32,
    deck_id: i32,
    score: i32,
) -> Result<bool> {
    if score <= 0 || live_difficulty_id <= 0 {
        return Ok(false);
    }
    let deck_detail = build_other_user_deck_detail_json(locale, model, panels, deck_id);
    store.upsert_voltage_ranking(user_id, live_difficulty_id, score, &deck_detail)
}

/// Backfills `u_voltage_ranking` from `UserModel.user_live_difficulty_by_difficulty_id` for any
/// player who already cleared `live_difficulty_id` with `max_score > 0` before ranking tracking
/// was enabled, so previously cleared songs appear immediately on the Song Ranking screen.
fn backfill_voltage_ranking_from_existing_clears(
    store: &UserDataStore,
    locale: &LocaleContext,
    live_difficulty_id: i32,
) -> Result<()> {
    let users = store.list_users(500)?;
    for u in users {
        let Some((model, panels)) = store.load_user_model(u.user_id)? else {
            continue;
        };
        let Some(uld) = model
            .user_live_difficulty_by_difficulty_id
            .get(&live_difficulty_id)
        else {
            continue;
        };
        if uld.max_score <= 0 {
            continue;
        }
        let existing = store.get_voltage_ranking(live_difficulty_id, u.user_id)?;
        if existing
            .as_ref()
            .is_some_and(|rec| rec.voltage_point >= uld.max_score)
        {
            continue;
        }
        let deck_id = model.user_status.latest_live_deck_id.max(1);
        let deck_detail = build_other_user_deck_detail_json(locale, &model, &panels, deck_id);
        let _ = store.upsert_voltage_ranking(
            u.user_id,
            live_difficulty_id,
            uld.max_score,
            &deck_detail,
        );
    }
    Ok(())
}

/// `/voltageRanking/getVoltageRanking` -> `GetVoltageRankingResponse`
pub fn handle_get_voltage_ranking(
    store: &UserDataStore,
    locale: &LocaleContext,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let live_difficulty_id = req
        .get("live_difficulty_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    if live_difficulty_id <= 0 {
        return Ok(json!({ "voltage_ranking_cells": [] }));
    }

    let _ = backfill_voltage_ranking_from_existing_clears(store, locale, live_difficulty_id);
    let records = store.list_voltage_rankings(live_difficulty_id, VOLTAGE_RANKING_LIMIT)?;
    let mut cells = Vec::with_capacity(records.len());
    for (idx, rec) in records.into_iter().enumerate() {
        let Some((model, _)) = store.load_user_model(rec.user_id)? else {
            continue;
        };
        cells.push(json!({
            "order": (idx + 1) as i32,
            "voltage_point": rec.voltage_point,
            "voltage_ranking_user": build_ranking_avatar_user_json(rec.user_id, &model)
        }));
    }

    Ok(json!({ "voltage_ranking_cells": cells }))
}

/// `/voltageRanking/getVoltageRankingDeck` -> `GetVoltageRankingDeckResponse`
pub fn handle_get_voltage_ranking_deck(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let live_difficulty_id = req
        .get("live_difficulty_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let target_uid = req
        .get("user_id")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .filter(|&id| id > 0)
        .unwrap_or(user_id);

    let (model, panels) = store
        .load_user_model(target_uid)?
        .or(store.load_user_model(user_id)?)
        .context("user not found")?;

    let saved_deck = if live_difficulty_id > 0 {
        store
            .get_voltage_ranking(live_difficulty_id, target_uid)?
            .and_then(|rec| serde_json::from_str::<Value>(&rec.deck_detail_json).ok())
    } else {
        None
    };

    let deck_detail = saved_deck.unwrap_or_else(|| {
        build_other_user_deck_detail_json(
            locale,
            &model,
            &panels,
            model.user_status.latest_live_deck_id.max(1),
        )
    });

    Ok(json!({
        "user": build_other_user_json(target_uid, &model),
        "deck_detail": deck_detail
    }))
}

// ============================================================================
// Live Events: Marathon (Story / Points) & Mining (Item Exchange)
// ============================================================================

pub fn current_visible_active_event(
    store: &UserDataStore,
    locale: &LocaleContext,
) -> Option<ActiveEventConfig> {
    let now = Utc::now().timestamp();
    let active = store.get_active_event().ok().flatten()?;
    if !active.is_visible_at(now) {
        return None;
    }
    let exists = match active.event_type {
        EVENT_TYPE1_MARATHON => locale
            .serverdata
            .events
            .marathons
            .contains_key(&active.event_id),
        EVENT_TYPE1_MINING => locale
            .serverdata
            .events
            .minings
            .contains_key(&active.event_id),
        _ => false,
    };
    if exists { Some(active) } else { None }
}

fn opened_story_number_for_points(points: i32, thresholds: &[i32; 8]) -> i32 {
    let mut opened = 1i32;
    for num in 1..=7 {
        if points >= thresholds[num] {
            opened = num as i32;
        }
    }
    opened
}

fn sync_opened_event_stories_to_history(
    locale: &LocaleContext,
    event_id: i32,
    opened_story_number: i32,
    model: &mut UserModel,
) {
    if let Some(rows) = locale
        .masterdata
        .story_event_stories_by_event
        .get(&event_id)
    {
        for story in rows {
            if story.story_number <= opened_story_number {
                model.user_story_event_history_by_id.insert(
                    story.story_event_id,
                    UserStoryEventHistory {
                        story_event_id: story.story_event_id,
                    },
                );
            }
        }
    }
}

fn ensure_marathon_starter_boosters(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    active: &ActiveEventConfig,
    model: &mut UserModel,
) {
    let now = Utc::now().timestamp();
    if active.event_type != EVENT_TYPE1_MARATHON || !active.is_playable_at(now) {
        return;
    }
    let Some(def) = locale.serverdata.events.marathons.get(&active.event_id) else {
        return;
    };
    if def.booster_item_id <= 0 {
        return;
    }
    let kv_key = format!("starter_booster_{}", active.event_id);
    let already_granted = store
        .get_kv(user_id, "event", &kv_key)
        .ok()
        .flatten()
        .and_then(|v| v.as_i64())
        == Some(active.start_at);
    if already_granted {
        return;
    }
    let _ = grant_content(
        store,
        locale,
        user_id,
        model,
        Content {
            content_type: CONTENT_TYPE_EVENT_MARATHON_BOOSTER,
            content_id: def.booster_item_id,
            content_amount: STARTER_MARATHON_BOOSTER_AMOUNT,
        },
    );
    let _ = store.set_kv(user_id, "event", &kv_key, &json!(active.start_at));
}

/// Keeps `UserModel`'s `user_event_marathon_by_event_master_id` / `user_event_mining_by_event_master_id`
/// synchronized with `u_event_user_progress` for the currently active event, syncs unlocked
/// episodes into `user_story_event_history_by_id` (Reread Event Episode), and grants starter
/// Marathon boosters once per event run.
pub fn sync_active_event_into_user_model(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    model: &mut UserModel,
) {
    let Some(active) = current_visible_active_event(store, locale) else {
        return;
    };
    let Ok(progress) = store.get_or_init_event_progress(active.event_id, user_id) else {
        return;
    };
    match active.event_type {
        EVENT_TYPE1_MARATHON => {
            let opened =
                opened_story_number_for_points(progress.event_point, &MARATHON_STORY_POINTS);
            model.user_event_marathon_by_event_master_id.insert(
                active.event_id,
                json!({
                    "event_master_id": active.event_id,
                    "event_point": progress.event_point,
                    "opened_story_number": opened,
                    "read_story_number": progress.read_story_number
                }),
            );
            sync_opened_event_stories_to_history(
                locale,
                active.event_id,
                opened.max(progress.read_story_number),
                model,
            );
            ensure_marathon_starter_boosters(store, locale, user_id, &active, model);
        }
        EVENT_TYPE1_MINING => {
            let opened = opened_story_number_for_points(progress.event_point, &MINING_STORY_POINTS);
            model.user_event_mining_by_event_master_id.insert(
                active.event_id,
                json!({
                    "event_master_id": active.event_id,
                    "event_point": progress.event_point,
                    "event_voltage_point": progress.voltage_total(),
                    "opened_story_number": opened,
                    "read_story_number": progress.read_story_number
                }),
            );
            sync_opened_event_stories_to_history(
                locale,
                active.event_id,
                opened.max(progress.read_story_number),
                model,
            );
        }
        _ => {}
    }
}

/// Builds `BootstrapPickupInfo` with `active_event` and compact transparent `appeal_gachas`
/// logos for the bottom-right Scouting triangle.
pub fn build_pickup_info_json(store: &UserDataStore, locale: &LocaleContext) -> Value {
    let now = Utc::now().timestamp();
    let active_event = current_visible_active_event(store, locale).map(|ev| {
        let booster_item_id: Option<i32> =
            if now < ev.expired_at && ev.event_type == EVENT_TYPE1_MARATHON {
                locale
                    .serverdata
                    .events
                    .marathons
                    .get(&ev.event_id)
                    .map(|m| m.booster_item_id)
            } else {
                None
            };
        json!({
            "event_id": ev.event_id,
            "start_at": ev.start_at,
            "closed_at": ev.expired_at,
            "end_at": ev.end_at,
            "event_type": ev.event_type,
            "booster_item_id": booster_item_id
        })
    });

    // Only emit compact transparent Scouting triangle logos here (never wide horizontal banners).
    let appeal_gachas: Vec<Value> = HOME_SCOUTING_APPEAL_LOGOS
        .iter()
        .copied()
        .filter(|path| locale.available_assets.has_texture(path))
        .map(|path| texture_struktur(Some(path)))
        .collect();

    json!({
        "active_event": active_event,
        "live_campaign_info": {
            "live_campaign_end_at": null,
            "live_daily_campaign_end_at": null,
            "live_extra_campaign_end_at": null,
            "live_challenge_campaign_end_at": null
        },
        "is_lesson_campaign": false,
        "appeal_gachas": appeal_gachas,
        "is_shop_sale": false,
        "is_sns_coin_sale": false
    })
}

/// Builds `BootstrapBanner` (`fetch_bootstrap_banner_response`) for the top-left Home screen
/// rectangular banner carousel, containing the active Live Event banner, active limited-time
/// Scouting banners, and EOS fallback banners so the carousel is never a blank white box.
pub fn build_bootstrap_banners_json(store: &UserDataStore, locale: &LocaleContext) -> Value {
    let now = Utc::now().timestamp();
    let assets = &locale.available_assets;
    let mut banners: Vec<Value> = Vec::new();
    let mut seen_ids: HashSet<i32> = HashSet::new();

    // 1. Active Live Event banner -> jumps directly to EventMarathonTop (47) or EventMiningTop (60).
    if let Some(active) = current_visible_active_event(store, locale) {
        if let Some(ev_banner) = event_banner_fallback(locale, active.event_id) {
            let transition_id = if active.event_type == EVENT_TYPE1_MARATHON {
                SCENE_ID_EVENT_MARATHON_TOP
            } else {
                SCENE_ID_EVENT_MINING_TOP
            };
            seen_ids.insert(active.event_id);
            banners.push(json!({
                "banner_master_id": active.event_id,
                "banner_image_asset_path": texture_struktur(Some(ev_banner)),
                "banner_type": BANNER_TYPE_EVENT,
                "expire_at": active.end_at,
                "transition_id": transition_id,
                "transition_parameter": active.event_id
            }));
        }

        // If Event Pick-Up Scouting is enabled, add a distinct Scouting carousel slide -> GachaMenu (9).
        if active.enable_event_gacha && active.is_playable_at(now) {
            let gacha_id = EVENT_GACHA_ID_BASE + active.event_id;
            if let Some(scout_tex) = assets.pick_texture(Some("@_c"), &[Some(">!G"), Some("/yf")])
                && seen_ids.insert(gacha_id)
            {
                banners.push(json!({
                    "banner_master_id": gacha_id,
                    "banner_image_asset_path": texture_struktur(Some(scout_tex)),
                    "banner_type": BANNER_TYPE_GACHA,
                    "expire_at": active.expired_at,
                    "transition_id": SCENE_ID_GACHA_MENU,
                    "transition_parameter": gacha_id
                }));
            }
        }
    }

    // 2. Active standalone Custom Pick-Up / Festival / Party Scouting banners -> GachaMenu (9).
    if let Ok(customs) = store.list_custom_gacha_banners() {
        for b in customs {
            if !b.is_active_at(now) || b.featured_card_ids.is_empty() {
                continue;
            }
            if let Some(tex) = assets.pick_texture(
                Some(b.banner_image_asset.as_str()),
                &[Some(">!G"), Some("@_c"), Some("/yf")],
            ) && seen_ids.insert(b.gacha_master_id)
            {
                banners.push(json!({
                    "banner_master_id": b.gacha_master_id,
                    "banner_image_asset_path": texture_struktur(Some(tex)),
                    "banner_type": BANNER_TYPE_GACHA,
                    "expire_at": b.end_at,
                    "transition_id": SCENE_ID_GACHA_MENU,
                    "transition_parameter": b.gacha_master_id
                }));
            }
        }
    }

    // 3. Pad with default EOS Festival Party Scouting banners when fewer than 3 slides exist
    //    so the top-left Home carousel is never empty even when idle.
    for g in &locale.serverdata.gacha_list {
        if banners.len() >= 3 {
            break;
        }
        if g.gacha_master_id == 999_999 || !seen_ids.insert(g.gacha_master_id) {
            continue;
        }
        let tex_opt = g
            .client_gacha
            .get("banner_image_asset")
            .and_then(|v| v.get("v"))
            .and_then(Value::as_str);
        if let Some(tex) = assets.pick_texture(tex_opt, &[]) {
            banners.push(json!({
                "banner_master_id": g.gacha_master_id,
                "banner_image_asset_path": texture_struktur(Some(tex)),
                "banner_type": BANNER_TYPE_GACHA,
                "expire_at": null,
                "transition_id": SCENE_ID_GACHA_MENU,
                "transition_parameter": g.gacha_master_id
            }));
        }
    }

    json!({
        "banners": banners
    })
}

/// Builds `LiveEventCommonInfo` for `/live/fetchLiveMusicSelect`.
pub fn build_live_event_common_info(store: &UserDataStore, locale: &LocaleContext) -> Value {
    let now = Utc::now().timestamp();
    let Some(ev) = current_visible_active_event(store, locale) else {
        return Value::Null;
    };
    if !ev.is_playable_at(now) {
        return Value::Null;
    }

    match ev.event_type {
        EVENT_TYPE1_MARATHON => {
            let booster = locale
                .serverdata
                .events
                .marathons
                .get(&ev.event_id)
                .map(|m| m.booster_item_id);
            json!({
                "event_id": ev.event_id,
                "event_type": ev.event_type,
                "closed_at": ev.expired_at,
                "banner_struktur": texture_struktur(None),
                "point_boost_content_id": booster,
                "event_musics": []
            })
        }
        EVENT_TYPE1_MINING => {
            let appeal_text = locale
                .dictionary
                .server_resolve("event_mining_music_appeal_text")
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| {
                    "<img src=\"Common/InlineImage/Icon/tex_inlineimage_icon_rank_vo_1\" width=\"40px\" height=\"40px\" offsety=\"-12px\"/>Voltage Ranking Song".to_string()
                });
            let musics: Vec<Value> = locale
                .serverdata
                .events
                .minings
                .get(&ev.event_id)
                .map(|m| {
                    m.competition_live_ids
                        .iter()
                        .map(|&live_id| {
                            json!({
                                "live_master_id": live_id,
                                "appeal_text": localized(&appeal_text),
                                "end_at": ev.expired_at
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "event_id": ev.event_id,
                "event_type": ev.event_type,
                "closed_at": ev.expired_at,
                "banner_struktur": texture_struktur(None),
                "point_boost_content_id": null,
                "event_musics": musics
            })
        }
        _ => Value::Null,
    }
}

fn rule_page_title(locale: &LocaleContext, page_num: usize, total_pages: usize) -> String {
    let label = locale
        .dictionary
        .server_resolve("event_rule")
        .filter(|s| !s.is_empty())
        .unwrap_or("Event Rules");
    if locale.language == "ko" {
        format!("{} {}", label, page_num)
    } else {
        format!("{} {}/{}", label, page_num, total_pages)
    }
}

fn resolve_member_name_assets<'a>(
    locale: &'a LocaleContext,
    card_id: i32,
) -> (
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
) {
    let assets = &locale.available_assets;
    let member_id = locale
        .masterdata
        .cards
        .get(&card_id)
        .map(|c| c.member_m_id)
        .unwrap_or(1);
    if let Some(a) = locale.serverdata.events.member_name_assets.get(&member_id) {
        (
            assets.pick_texture(Some(a.main_name_top_asset_path.as_str()), &[]),
            assets.pick_texture(Some(a.main_name_bottom_asset_path.as_str()), &[]),
            assets.pick_texture(Some(a.sub_name_top_asset_path.as_str()), &[]),
            assets.pick_texture(Some(a.sub_name_bottom_asset_path.as_str()), &[]),
        )
    } else {
        (None, None, None, None)
    }
}

/// Guaranteed-present fallback rule description pages from Event #30001 (present in EOS GL `asset_a_en.db`).
fn fallback_rule_pages<'a>(locale: &'a LocaleContext) -> Vec<&'a str> {
    let assets = &locale.available_assets;
    if let Some(m1) = locale.serverdata.events.marathons.get(&30001) {
        let valid: Vec<&str> = m1
            .rule_description_pages
            .iter()
            .map(String::as_str)
            .filter(|p| assets.has_texture(p))
            .collect();
        if !valid.is_empty() {
            return valid;
        }
    }
    Vec::new()
}

fn resolve_rule_pages_json(locale: &LocaleContext, pages: &[String]) -> Vec<Value> {
    let assets = &locale.available_assets;
    let mut valid_paths: Vec<&str> = pages
        .iter()
        .map(String::as_str)
        .filter(|p| assets.has_texture(p))
        .collect();
    if valid_paths.is_empty() {
        valid_paths = fallback_rule_pages(locale);
    }
    let total_pages = valid_paths.len();
    valid_paths
        .into_iter()
        .enumerate()
        .map(|(idx, path)| {
            json!({
                "page": (idx + 1) as i32,
                "title": localized(&rule_page_title(locale, idx + 1, total_pages)),
                "image_asset_path": texture_struktur(Some(path))
            })
        })
        .collect()
}

/// Official generic/menu BGMs guaranteed in `package_key = 'main'` (`m_generic_bgm` / `m_scene_bgm`).
/// Do NOT fall back to `bgm_0002`, which belongs only to on-demand `story:ES/*` packs.
const FALLBACK_EVENT_BGMS: &[&str] = &["bgm_0018", "bgm_0019", "bgm_0027", "bgm_0028"];

fn event_banner_fallback<'a>(locale: &'a LocaleContext, event_id: i32) -> Option<&'a str> {
    locale
        .masterdata
        .story_event_banners
        .get(&event_id)
        .map(String::as_str)
        .filter(|p| locale.available_assets.has_texture(p))
}

/// Picks a full-screen event background guaranteed to live in `package_key = 'main'`
/// (used when an event's own `background_image_path` lives only in an on-demand `story:*` pack,
/// such as Marathon #30001's `:Y` in pack `7d2sna`).
fn event_background_fallback<'a>(locale: &'a LocaleContext) -> Option<&'a str> {
    const PREFERRED_EVENTS: &[i32] = &[30018, 30005, 30008, 30015, 30027, 30035];
    for &eid in PREFERRED_EVENTS {
        if let Some(bg) = locale
            .serverdata
            .events
            .marathons
            .get(&eid)
            .and_then(|m| m.background_image_path.as_deref())
            && locale.available_assets.has_texture(bg)
        {
            return Some(bg);
        }
    }
    locale
        .serverdata
        .events
        .marathons
        .values()
        .filter_map(|m| m.background_image_path.as_deref())
        .find(|bg| locale.available_assets.has_texture(bg))
}

fn compute_user_rank_from_sorted(rankings: &[(i32, i32)], user_id: i32) -> i32 {
    let mut prev_score = -1i32;
    let mut order = 0i32;
    for (idx, &(uid, score)) in rankings.iter().enumerate() {
        if idx == 0 || score != prev_score {
            order = (idx + 1) as i32;
            prev_score = score;
        }
        if uid == user_id {
            return order;
        }
    }
    0
}

fn marathon_next_reward(def: &EventMarathonDef, event_point: i32) -> (Option<i32>, Option<Value>) {
    if let Some(tier) = def
        .point_rewards
        .iter()
        .find(|r| r.required_point > event_point)
    {
        let content = def
            .reward_groups
            .get(&tier.reward_group_id)
            .and_then(|v| v.first())
            .map(|c| content_json(c.content_type, c.content_id, c.content_amount));
        return (Some(tier.required_point), content);
    }
    (None, None)
}

/// `/eventMarathon/fetchEventMarathon` -> `FetchEventMarathonResponse` (or RecoverableException)
pub fn handle_fetch_event_marathon(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let req_event_id = req.get("event_id").and_then(Value::as_i64).unwrap_or(0) as i32;

    let Some(active) = current_visible_active_event(store, locale) else {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MARATHON_OUT_OF_DATE }),
            1,
        ));
    };
    if active.event_type != EVENT_TYPE1_MARATHON
        || (req_event_id > 0 && req_event_id != active.event_id)
    {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MARATHON_OUT_OF_DATE }),
            1,
        ));
    }
    let Some(def) = locale.serverdata.events.marathons.get(&active.event_id) else {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MARATHON_OUT_OF_DATE }),
            1,
        ));
    };

    let _ = store.distribute_active_event_ranking_rewards(locale, false);

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    let mut progress = store.get_or_init_event_progress(active.event_id, user_id)?;
    let is_first_access = progress.is_first_access;

    let assets = &locale.available_assets;
    let banner_fallback = event_banner_fallback(locale, active.event_id);
    let board_base_fallback = locale
        .serverdata
        .events
        .marathons
        .get(&30001)
        .and_then(|m| m.board_base_image_path.as_deref())
        .or(Some("+6I"));

    let mut board_things: Vec<Value> = Vec::new();
    if !def.board_memos.is_empty() {
        let memo_idx = match progress.read_story_number {
            0 => 0,
            n if n >= 7 => 2.min(def.board_memos.len() - 1),
            _ => 1.min(def.board_memos.len() - 1),
        };
        let memo = &def.board_memos[memo_idx];
        if assets.has_texture(&memo.image_thumbnail_asset_path) {
            board_things.push(json!({
                "event_marathon_board_position_type": memo.event_marathon_board_position_type,
                "position": memo.position,
                "add_story_number": memo.add_story_number,
                "priority": memo.priority,
                "image_thumbnail_asset_path": texture_struktur(Some(&memo.image_thumbnail_asset_path)),
                "is_effect": false
            }));
        }
    }
    let unlocked_pics = (progress.read_story_number.max(0) as usize).min(def.board_pictures.len());
    let board_is_effect = unlocked_pics > 0 && progress.is_new;
    for (idx, pic) in def.board_pictures.iter().take(unlocked_pics).enumerate() {
        if !assets.has_texture(&pic.image_thumbnail_asset_path) {
            continue;
        }
        let is_effect = board_is_effect && idx + 1 == unlocked_pics;
        board_things.push(json!({
            "event_marathon_board_position_type": pic.event_marathon_board_position_type,
            "position": pic.position,
            "add_story_number": pic.add_story_number,
            "priority": pic.priority,
            "image_thumbnail_asset_path": texture_struktur(Some(&pic.image_thumbnail_asset_path)),
            "is_effect": is_effect
        }));
    }

    if board_is_effect || is_first_access {
        progress.is_first_access = false;
        progress.is_new = false;
        store.save_event_progress(&progress)?;
    }

    sync_active_event_into_user_model(store, locale, user_id, &mut model);
    store.save_user_model(user_id, &model, &panels)?;

    let mut story_rows: Vec<&idolfestive_gamedata::StoryEventDetailRow> = locale
        .masterdata
        .story_event_stories_by_event
        .get(&active.event_id)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default();
    story_rows.sort_by(|a, b| b.story_number.cmp(&a.story_number));

    let stories: Vec<Value> = story_rows
        .into_iter()
        .map(|s| {
            let req_pt = MARATHON_STORY_POINTS
                .get(s.story_number.clamp(1, 7) as usize)
                .copied()
                .unwrap_or(0);
            json!({
                "event_marathon_story_id": s.story_event_id,
                "story_number": s.story_number,
                "is_prologue": false,
                "required_event_point": req_pt,
                "story_banner_thumbnail_path": texture_struktur(assets.pick_texture(Some(&s.banner_thumbnail_path), &[banner_fallback])),
                "story_detail_thumbnail_path": texture_struktur(assets.pick_texture(Some(&s.detail_thumbnail_path), &[banner_fallback])),
                "title": localized(&locale.dictionary.resolve(&s.title_key)),
                "description": localized(&locale.dictionary.resolve(&s.description_key)),
                "scenario_script_asset_path": adv_script_struktur(&s.scenario_script_asset_path)
            })
        })
        .collect();

    let build_topics = |rows: &[idolfestive_gamedata::EventTopicRewardRow]| -> Vec<Value> {
        rows.iter()
            .map(|r| {
                let (mt, mb, st, sb) = resolve_member_name_assets(locale, r.reward_card_id);
                json!({
                    "display_order": r.display_order,
                    "reward_content": content_json(CONTENT_TYPE_CARD, r.reward_card_id, r.reward_card_amount),
                    "main_name_top_asset_path": texture_struktur(mt),
                    "main_name_bottom_asset_path": texture_struktur(mb),
                    "sub_name_top_asset_path": texture_struktur(st),
                    "sub_name_bottom_asset_path": texture_struktur(sb)
                })
            })
            .collect()
    };

    let point_reward_rows: Vec<Value> = def
        .point_rewards
        .iter()
        .map(|p| {
            json!({
                "required_point": p.required_point,
                "reward_group_id": p.reward_group_id
            })
        })
        .collect();

    let ranking_reward_rows: Vec<Value> = def
        .ranking_rewards
        .iter()
        .map(|r| {
            json!({
                "ranking_reward_master_id": r.ranking_reward_master_id,
                "upper_rank": r.upper_rank,
                "lower_rank": r.lower_rank,
                "reward_group_id": r.reward_group_id,
                "ranking_result_prize_type": r.ranking_result_prize_type
            })
        })
        .collect();

    let reward_master_rows: Vec<Value> = def
        .reward_rows
        .iter()
        .map(|r| {
            json!({
                "reward_group_id": r.reward_group_id,
                "reward_content": content_json(
                    r.reward_content.content_type,
                    r.reward_content.content_id,
                    r.reward_content.content_amount
                ),
                "display_order": r.display_order
            })
        })
        .collect();

    let rule_pages = resolve_rule_pages_json(locale, &def.rule_description_pages);

    let bonus_cards: Vec<Value> = def
        .bonus_popup_order_cards
        .iter()
        .map(|b| {
            json!({
                "card_matser_id": b.card_matser_id,
                "display_line": b.display_line,
                "display_order": b.display_order,
                "is_gacha": b.is_gacha
            })
        })
        .collect();

    let mut bonus_member_ids: Vec<i32> = locale
        .masterdata
        .event_marathon_bonus_members
        .get(&active.event_id)
        .map(|m| m.keys().copied().collect())
        .unwrap_or_default();
    bonus_member_ids.sort_unstable();
    let bonus_members: Vec<Value> = bonus_member_ids
        .into_iter()
        .map(|mid| {
            json!({
                "member_matser_id": mid,
                "display_line": 3,
                "display_order": mid
            })
        })
        .collect();

    let all_ranks = store.list_event_point_rankings(active.event_id, 10_000)?;
    let my_order = compute_user_rank_from_sorted(&all_ranks, user_id);
    let (next_pt, next_content) = marathon_next_reward(def, progress.event_point);

    let bg_fallback = event_background_fallback(locale);
    let resolved_title_img =
        assets.pick_texture(def.title_image_path.as_deref(), &[banner_fallback]);
    let resolved_bg_img = assets.pick_texture(
        def.background_image_path.as_deref(),
        &[bg_fallback, banner_fallback],
    );
    let resolved_board_base = assets.pick_texture(
        def.board_base_image_path.as_deref(),
        &[board_base_fallback, banner_fallback],
    );
    let resolved_board_deco = assets.pick_texture(def.board_deco_image_path.as_deref(), &[]);
    let resolved_bgm = assets.pick_sound(def.bgm_asset_path.as_deref(), FALLBACK_EVENT_BGMS);
    let active_gacha_id =
        if active.enable_event_gacha && active.is_playable_at(Utc::now().timestamp()) {
            EVENT_GACHA_ID_BASE + active.event_id
        } else {
            0
        };

    Ok((
        json!({
            "event_marathon_top_status": {
                "event_id": active.event_id,
                "is_first_access": is_first_access,
                "start_at": active.start_at,
                "end_at": active.end_at,
                "result_at": active.result_at,
                "expired_at": active.expired_at,
                "title_image_path": texture_struktur(resolved_title_img),
                "background_image_path": texture_struktur(resolved_bg_img),
                "user_ranking_status": {
                    "order": my_order,
                    "total_point": progress.event_point,
                    "next_reward_point": next_pt,
                    "reward_content": next_content
                },
                "board_status": {
                    "board_thing_master_rows": board_things,
                    "is_effect": board_is_effect,
                    "board_base_image_path": texture_struktur(resolved_board_base),
                    "board_deco_image_path": texture_struktur(resolved_board_deco)
                },
                "story_status": {
                    "read_story_number": progress.read_story_number,
                    "stories": stories
                },
                "event_total_topic_reward_info": build_topics(&def.total_topic_rewards),
                "event_ranking_topic_reward_info": build_topics(&def.ranking_topic_rewards),
                "event_marathon_point_reward_master_rows": point_reward_rows,
                "max_loop_count": 0,
                "event_marathon_point_loop_reward_master_rows": [],
                "event_marathon_ranking_reward_master_rows": ranking_reward_rows,
                "event_marathon_reward_master_rows": reward_master_rows,
                "event_marathon_rule_description_page_master_rows": rule_pages,
                "bgm_asset_path": sound_struktur(resolved_bgm),
                "event_marathon_bonus_popup_order_card_mater_rows": bonus_cards,
                "event_marathon_bonus_popup_order_member_mater_rows": bonus_members,
                "gacha_master_id": active_gacha_id
            },
            "user_model_diff": model
        }),
        0,
    ))
}

/// `/eventMarathon/finishEventStory` & `/eventMining/finishEventMiningStory`
pub fn handle_finish_event_story(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    is_mining: bool,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let story_id = req
        .get("story_event_master_id")
        .or_else(|| req.get("event_story_master_id"))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;

    if let Some(is_auto) = req.get("is_auto_mode").and_then(Value::as_bool) {
        model.user_status.is_auto_mode = is_auto;
    }

    if let Some(active) = current_visible_active_event(store, locale) {
        let expected_type = if is_mining {
            EVENT_TYPE1_MINING
        } else {
            EVENT_TYPE1_MARATHON
        };
        if active.event_type == expected_type
            && let Some(rows) = locale
                .masterdata
                .story_event_stories_by_event
                .get(&active.event_id)
            && let Some(story) = rows.iter().find(|s| s.story_event_id == story_id)
        {
            let mut progress = store.get_or_init_event_progress(active.event_id, user_id)?;
            if story.story_number > progress.read_story_number {
                progress.read_story_number = story.story_number;
                progress.is_new = true;
                store.save_event_progress(&progress)?;
            }
            model.user_story_event_history_by_id.insert(
                story.story_event_id,
                UserStoryEventHistory {
                    story_event_id: story.story_event_id,
                },
            );
            sync_active_event_into_user_model(store, locale, user_id, &mut model);
        }
    }

    store.save_user_model(user_id, &model, &panels)?;
    Ok(json!({ "user_model": model }))
}

fn build_event_ranking_cells_json(
    store: &UserDataStore,
    rankings: &[(i32, i32)],
    user_field_name: &str,
) -> Result<Vec<Value>> {
    let mut cells = Vec::new();
    let mut prev_score = -1i32;
    let mut order = 0i32;
    for (idx, &(uid, score)) in rankings.iter().enumerate() {
        if idx == 0 || score != prev_score {
            order = (idx + 1) as i32;
            prev_score = score;
        }
        let Some((model, _)) = store.load_user_model(uid)? else {
            continue;
        };
        let mut obj = serde_json::Map::new();
        obj.insert("order".into(), json!(order));
        obj.insert("event_point".into(), json!(score));
        obj.insert(
            user_field_name.into(),
            build_ranking_avatar_user_json(uid, &model),
        );
        cells.push(Value::Object(obj));
    }
    Ok(cells)
}

fn build_centered_my_ranking_cells(
    store: &UserDataStore,
    all_rankings: &[(i32, i32)],
    user_id: i32,
    user_field_name: &str,
) -> Result<Vec<Value>> {
    let Some(my_pos) = all_rankings.iter().position(|&(uid, _)| uid == user_id) else {
        return Ok(Vec::new());
    };
    let start = my_pos.saturating_sub(39);
    let end = (start + 81).min(all_rankings.len());
    let mut cells = Vec::with_capacity(end.saturating_sub(start));
    let mut prev_score = -1i32;
    let mut order = 0i32;
    for (idx, &(uid, score)) in all_rankings.iter().enumerate() {
        if idx == 0 || score != prev_score {
            order = (idx + 1) as i32;
            prev_score = score;
        }
        if idx < start {
            continue;
        }
        if idx >= end {
            break;
        }
        let Some((model, _)) = store.load_user_model(uid)? else {
            continue;
        };
        let mut obj = serde_json::Map::new();
        obj.insert("order".into(), json!(order));
        obj.insert("event_point".into(), json!(score));
        obj.insert(
            user_field_name.into(),
            build_ranking_avatar_user_json(uid, &model),
        );
        cells.push(Value::Object(obj));
    }
    Ok(cells)
}

fn build_friend_ranking_cells(
    store: &UserDataStore,
    all_rankings: &[(i32, i32)],
    user_id: i32,
    user_field_name: &str,
) -> Result<Vec<Value>> {
    let subset: Vec<(i32, i32)> = all_rankings
        .iter()
        .copied()
        .filter(|&(uid, _)| uid == user_id)
        .collect();
    build_event_ranking_cells_json(store, &subset, user_field_name)
}

fn border_point_for_tier(rankings: &[(i32, i32)], upper: i32, lower: i32) -> i32 {
    if let Some(&(_, score)) = rankings.get((lower as usize).saturating_sub(1)) {
        return score;
    }
    // On small private servers with fewer than `lower` players, show the lowest positive score
    // in the top tier (1-50) so the sidebar displays live points instead of `-`.
    if upper == 1 {
        return rankings
            .iter()
            .rev()
            .find(|(_, s)| *s > 0)
            .map(|(_, s)| *s)
            .unwrap_or(0);
    }
    0
}

fn build_marathon_ranking_borders(rankings: &[(i32, i32)]) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, &upper) in EVENT_RANKING_UPPER_RANKS.iter().enumerate() {
        let lower = if i + 1 < EVENT_RANKING_UPPER_RANKS.len() {
            EVENT_RANKING_UPPER_RANKS[i + 1] - 1
        } else {
            -1
        };
        if lower != -1 {
            let border_pt = border_point_for_tier(rankings, upper, lower);
            out.push(json!({
                "ranking_border_point": border_pt,
                "ranking_border_master_row": {
                    "ranking_type": EVENT_COMMON_RANKING_TYPE_ALL,
                    "upper_rank": upper,
                    "lower_rank": lower,
                    "display_order": (i + 1) as i32
                }
            }));
        } else {
            out.push(json!({
                "ranking_border_point": 0,
                "ranking_border_master_row": {
                    "ranking_type": EVENT_COMMON_RANKING_TYPE_ALL,
                    "upper_rank": upper,
                    "lower_rank": null,
                    "display_order": (i + 1) as i32
                }
            }));
        }
        if i == 0 {
            out.push(json!({
                "ranking_border_point": 0,
                "ranking_border_master_row": {
                    "ranking_type": EVENT_COMMON_RANKING_TYPE_FRIEND,
                    "upper_rank": 1,
                    "lower_rank": null,
                    "display_order": 1
                }
            }));
        }
        if lower == -1 {
            break;
        }
    }
    out
}

fn build_mining_ranking_borders(rankings: &[(i32, i32)], category: i32) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, &upper) in EVENT_RANKING_UPPER_RANKS.iter().enumerate() {
        let lower = if i + 1 < EVENT_RANKING_UPPER_RANKS.len() {
            EVENT_RANKING_UPPER_RANKS[i + 1] - 1
        } else {
            -1
        };
        if lower != -1 {
            let border_pt = border_point_for_tier(rankings, upper, lower);
            out.push(json!({
                "ranking_border_point": border_pt,
                "ranking_border_master_row": {
                    "ranking_category": category,
                    "ranking_type": EVENT_COMMON_RANKING_TYPE_ALL,
                    "upper_rank": upper,
                    "lower_rank": lower,
                    "display_order": (i + 1) as i32
                }
            }));
        } else {
            out.push(json!({
                "ranking_border_point": 0,
                "ranking_border_master_row": {
                    "ranking_category": category,
                    "ranking_type": EVENT_COMMON_RANKING_TYPE_ALL,
                    "upper_rank": upper,
                    "lower_rank": null,
                    "display_order": (i + 1) as i32
                }
            }));
        }
        if i == 0 {
            out.push(json!({
                "ranking_border_point": 0,
                "ranking_border_master_row": {
                    "ranking_category": category,
                    "ranking_type": EVENT_COMMON_RANKING_TYPE_FRIEND,
                    "upper_rank": 1,
                    "lower_rank": null,
                    "display_order": 1
                }
            }));
        }
        if lower == -1 {
            break;
        }
    }
    out
}

/// `/eventMarathonRanking/fetchEventMarathonRanking`
pub fn handle_fetch_event_marathon_ranking(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let req_event_id = req.get("event_id").and_then(Value::as_i64).unwrap_or(0) as i32;

    let Some(active) = current_visible_active_event(store, locale) else {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MARATHON_OUT_OF_DATE }),
            1,
        ));
    };
    if active.event_type != EVENT_TYPE1_MARATHON
        || (req_event_id > 0 && req_event_id != active.event_id)
    {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MARATHON_OUT_OF_DATE }),
            1,
        ));
    }

    let mut all_ranks = store.list_event_point_rankings(active.event_id, 10_000)?;
    if all_ranks.is_empty() {
        // Ensure the requesting participant is persisted so opening Ranking before the first
        // Live Show still displays a live leaderboard instead of "Could not find ranking data".
        let progress = store.get_or_init_event_progress(active.event_id, user_id)?;
        let _ = store.save_event_progress(&progress);
        all_ranks = store.list_event_point_rankings_including_zero(active.event_id, 10_000)?;
    }

    let top_slice = &all_ranks[..all_ranks.len().min(EVENT_RANKING_LIMIT)];
    let top_cells =
        build_event_ranking_cells_json(store, top_slice, "event_marathon_ranking_user")?;
    let my_cells =
        build_centered_my_ranking_cells(store, &all_ranks, user_id, "event_marathon_ranking_user")?;
    let friend_cells =
        build_friend_ranking_cells(store, &all_ranks, user_id, "event_marathon_ranking_user")?;
    let borders = build_marathon_ranking_borders(&all_ranks);

    Ok((
        json!({
            "top_ranking_cells": top_cells,
            "my_ranking_cells": my_cells,
            "friend_ranking_cells": friend_cells,
            "ranking_border_info": borders
        }),
        0,
    ))
}

/// `/eventMining/fetchEventMining` -> `FetchEventMiningResponse`
pub fn handle_fetch_event_mining(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let req_event_id = req.get("event_id").and_then(Value::as_i64).unwrap_or(0) as i32;

    let Some(active) = current_visible_active_event(store, locale) else {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MINING_OUT_OF_DATE }),
            1,
        ));
    };
    if active.event_type != EVENT_TYPE1_MINING
        || (req_event_id > 0 && req_event_id != active.event_id)
    {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MINING_OUT_OF_DATE }),
            1,
        ));
    }
    let Some(def) = locale.serverdata.events.minings.get(&active.event_id) else {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MINING_OUT_OF_DATE }),
            1,
        ));
    };

    let _ = store.distribute_active_event_ranking_rewards(locale, false);

    let (mut model, panels) = store.load_user_model(user_id)?.context("user not found")?;
    let mut progress = store.get_or_init_event_progress(active.event_id, user_id)?;
    let is_add_new_panel = progress.is_new;
    if progress.is_new || progress.is_first_access {
        progress.is_new = false;
        progress.is_first_access = false;
        store.save_event_progress(&progress)?;
    }

    sync_active_event_into_user_model(store, locale, user_id, &mut model);
    store.save_user_model(user_id, &model, &panels)?;

    let assets = &locale.available_assets;
    let banner_fallback = event_banner_fallback(locale, active.event_id);

    // Stories (sorted descending by story_number to match official / Go order)
    let mut story_rows: Vec<&idolfestive_gamedata::StoryEventDetailRow> = locale
        .masterdata
        .story_event_stories_by_event
        .get(&active.event_id)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default();
    story_rows.sort_by(|a, b| b.story_number.cmp(&a.story_number));

    let stories: Vec<Value> = story_rows
        .iter()
        .map(|s| {
            let req_pt = MINING_STORY_POINTS
                .get(s.story_number.clamp(1, 7) as usize)
                .copied()
                .unwrap_or(0);
            json!({
                "event_mining_story_id": s.story_event_id,
                "story_number": s.story_number,
                "is_prologue": false,
                "required_event_point": req_pt,
                "story_banner_thumbnail_path": texture_struktur(assets.pick_texture(Some(&s.banner_thumbnail_path), &[banner_fallback])),
                "story_detail_thumbnail_path": texture_struktur(assets.pick_texture(Some(&s.detail_thumbnail_path), &[banner_fallback])),
                "title": localized(&locale.dictionary.resolve(&s.title_key)),
                "description": localized(&locale.dictionary.resolve(&s.description_key)),
                "scenario_script_asset_path": adv_script_struktur(&s.scenario_script_asset_path)
            })
        })
        .collect();

    // Topic rewards
    let point_topics: Vec<Value> = def
        .point_ranking_topic_rewards
        .iter()
        .map(|r| {
            let (mt, mb, st, sb) = resolve_member_name_assets(locale, r.reward_card_id);
            json!({
                "display_order": r.display_order,
                "reward_content": content_json(CONTENT_TYPE_CARD, r.reward_card_id, r.reward_card_amount),
                "main_name_top_asset_path": texture_struktur(mt),
                "main_name_bottom_asset_path": texture_struktur(mb),
                "sub_name_top_asset_path": texture_struktur(st),
                "sub_name_bottom_asset_path": texture_struktur(sb),
                "ranking_category": EVENT_RANKING_CATEGORY_POINT,
                "single_picture_asset_path": texture_struktur(None)
            })
        })
        .collect();
    let voltage_topic_img = assets.pick_texture(
        Some(&def.voltage_ranking_topic_reward_asset_path),
        &[banner_fallback],
    );
    let voltage_topics = vec![json!({
        "display_order": 1,
        "reward_content": content_json(12, 1700, 1),
        "main_name_top_asset_path": texture_struktur(None),
        "main_name_bottom_asset_path": texture_struktur(None),
        "sub_name_top_asset_path": texture_struktur(None),
        "sub_name_bottom_asset_path": texture_struktur(None),
        "ranking_category": EVENT_RANKING_CATEGORY_VOLTAGE,
        "single_picture_asset_path": texture_struktur(voltage_topic_img)
    })];

    let build_tier_rows = |tiers: &[idolfestive_gamedata::EventRankingRewardTier]| -> Vec<Value> {
        tiers
            .iter()
            .map(|r| {
                json!({
                    "ranking_reward_master_id": r.ranking_reward_master_id,
                    "upper_rank": r.upper_rank,
                    "lower_rank": r.lower_rank,
                    "reward_group_id": r.reward_group_id,
                    "ranking_result_prize_type": r.ranking_result_prize_type
                })
            })
            .collect()
    };

    let reward_rows: Vec<Value> = def
        .reward_rows
        .iter()
        .map(|r| {
            json!({
                "reward_group_id": r.reward_group_id,
                "reward_content": content_json(
                    r.reward_content.content_type,
                    r.reward_content.content_id,
                    r.reward_content.content_amount
                ),
                "display_order": r.display_order
            })
        })
        .collect();

    let rule_pages = resolve_rule_pages_json(locale, &def.rule_description_pages);

    // Animation cells (max 2, matching Go priority rules; omit animations whose movie is missing from client DB)
    let mut anim_cells: Vec<Value> = Vec::new();
    let valid_ev_anim = def.event_animation.as_ref().filter(|a| {
        assets.has_movie(&a.movie_asset_path) && assets.has_movie(&a.popup_movie_asset_path)
    });
    let valid_gacha_anim = def.gacha_animations.iter().find(|a| {
        assets.has_movie(&a.movie_asset_path) && assets.has_movie(&a.popup_movie_asset_path)
    });
    if let (Some(ev_anim), Some(gacha_anim)) = (valid_ev_anim, valid_gacha_anim) {
        let make_anim = |a: &idolfestive_gamedata::EventMiningAnimationCell, priority: i32| {
            json!({
                "event_mining_master_id": active.event_id,
                "thumbnail_cell_id": a.thumbnail_cell_id,
                "add_story_number": 0,
                "priority": priority,
                "movie_asset_path": movie_struktur(&a.movie_asset_path),
                "is_popup": a.is_popup,
                "popup_movie_asset_path": movie_struktur(&a.popup_movie_asset_path),
                "popup_comment": a.popup_comment.as_deref().map(localized),
                "is_big": a.is_big,
                "start_at": active.start_at,
                "end_at": active.end_at
            })
        };
        if progress.read_story_number < 7 {
            anim_cells.push(make_anim(gacha_anim, 160));
        } else {
            anim_cells.push(make_anim(ev_anim, 210));
            anim_cells.push(make_anim(gacha_anim, 260));
        }
    }

    // Still cells unlocked up to read_story_number (fall back to verified story art when EOS DB pruned pre-EOS cell packs)
    let story_thumb_for = |story_no: i32| -> (Option<&str>, Option<&str>) {
        if let Some(s) = story_rows
            .iter()
            .find(|r| r.story_number == story_no.max(1))
            .or_else(|| story_rows.last())
        {
            (
                Some(s.banner_thumbnail_path.as_str()),
                Some(s.detail_thumbnail_path.as_str()),
            )
        } else {
            (None, None)
        }
    };
    let still_cells: Vec<Value> = def
        .still_cells
        .iter()
        .filter(|c| c.add_story_number <= progress.read_story_number)
        .filter_map(|c| {
            let (st_banner, st_detail) = story_thumb_for(c.add_story_number);
            let thumb = assets.pick_texture(
                Some(&c.image_thumbnail_asset_path),
                &[st_banner, st_detail, banner_fallback],
            )?;
            let popup = assets.pick_texture(
                Some(&c.popup_image_thumbnail_asset_path),
                &[st_detail, st_banner, banner_fallback],
            );
            Some(json!({
                "event_mining_master_id": active.event_id,
                "thumbnail_cell_id": c.thumbnail_cell_id,
                "add_story_number": c.add_story_number,
                "priority": c.priority,
                "image_thumbnail_asset_path": texture_struktur(Some(thumb)),
                "is_popup": c.is_popup && popup.is_some(),
                "popup_image_thumbnail_asset_path": texture_struktur(popup),
                "popup_comment": c.popup_comment.as_deref().map(localized),
                "is_big": c.is_big
            }))
        })
        .collect();

    let still_sub_cells: Vec<Value> = def
        .still_sub_cells
        .iter()
        .filter(|c| {
            assets.has_texture(&c.image_thumbnail_asset_path)
                && (!c.is_popup || assets.has_texture(&c.popup_image_thumbnail_asset_path))
        })
        .map(|c| {
            json!({
                "event_mining_master_id": active.event_id,
                "panel_set_id": c.panel_set_id,
                "thumbnail_cell_id": c.thumbnail_cell_id,
                "priority": c.priority,
                "image_thumbnail_asset_path": texture_struktur(Some(&c.image_thumbnail_asset_path)),
                "is_popup": c.is_popup,
                "popup_image_thumbnail_asset_path": texture_struktur(assets.pick_texture(Some(&c.popup_image_thumbnail_asset_path), &[]))
            })
        })
        .collect();

    // Like member rows (featured bonus card members across thumbnail cells 16..=26)
    let mut featured_members: Vec<i32> = locale
        .masterdata
        .event_mining_bonus_cards
        .get(&active.event_id)
        .map(|cards| {
            cards
                .keys()
                .filter_map(|cid| locale.masterdata.cards.get(cid).map(|c| c.member_m_id))
                .collect::<HashSet<i32>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default();
    featured_members.sort_unstable();
    let mut like_member_rows = Vec::new();
    for cell_num in 16..=26 {
        let cell_id = if active.event_id > 31001 {
            active.event_id * 100 + cell_num
        } else {
            cell_num
        };
        for &mid in &featured_members {
            like_member_rows.push(json!({
                "thumbnail_cell_id": cell_id,
                "member_id": mid
            }));
        }
    }

    let cell_states: Vec<Value> = progress
        .liked_cells
        .iter()
        .map(|&cid| {
            json!({
                "thumbnail_cell_id": cid,
                "is_like": true
            })
        })
        .collect();

    let bonus_cards: Vec<Value> = def
        .bonus_popup_order_cards
        .iter()
        .map(|b| {
            json!({
                "card_matser_id": b.card_matser_id,
                "display_line": b.display_line,
                "display_order": b.display_order,
                "is_gacha": b.is_gacha
            })
        })
        .collect();

    let comp_rows: Vec<Value> = def
        .competition_live_ids
        .iter()
        .map(|&live_id| json!({ "live_id": live_id }))
        .collect();

    let best_scores: Vec<Value> = progress
        .best_scores
        .iter()
        .map(|s| {
            json!({
                "live_id": s.live_id,
                "frame_no": s.frame_no,
                "live_difficulty_id": s.live_difficulty_id,
                "score": s.score
            })
        })
        .collect();

    let pt_ranks = store.list_event_point_rankings(active.event_id, 10_000)?;
    let vp_ranks = store.list_event_voltage_rankings(active.event_id, 10_000)?;
    let pt_order = compute_user_rank_from_sorted(&pt_ranks, user_id);
    let vp_order = compute_user_rank_from_sorted(&vp_ranks, user_id);

    let bg_fallback = event_background_fallback(locale);
    let resolved_title_img = assets.pick_texture(Some(&def.title_image_path), &[banner_fallback]);
    let resolved_bg_img = assets.pick_texture(
        Some(&def.background_image_path),
        &[bg_fallback, banner_fallback],
    );
    let resolved_bgm = assets.pick_sound(Some(&def.bgm_asset_path), FALLBACK_EVENT_BGMS);
    let active_gacha_id =
        if active.enable_event_gacha && active.is_playable_at(Utc::now().timestamp()) {
            EVENT_GACHA_ID_BASE + active.event_id
        } else {
            0
        };

    Ok((
        json!({
            "event_mining_top_status": {
                "event_id": active.event_id,
                "start_at": active.start_at,
                "end_at": active.end_at,
                "result_at": active.result_at,
                "expired_at": active.expired_at,
                "title_image_path": texture_struktur(resolved_title_img),
                "user_ranking_status": {
                    "point_ranking_order": pt_order,
                    "point_ranking_total_point": progress.event_point,
                    "voltage_ranking_order": vp_order,
                    "voltage_ranking_point": progress.voltage_total()
                },
                "story_status": {
                    "read_story_number": progress.read_story_number,
                    "stories": stories
                },
                "event_mining_point_ranking_reward_master_rows": build_tier_rows(&def.point_ranking_rewards),
                "event_mining_voltage_ranking_reward_master_rows": build_tier_rows(&def.voltage_ranking_rewards),
                "event_mining_reward_master_rows": reward_rows,
                "event_mining_rule_description_page_master_rows": rule_pages,
                "event_point_ranking_topic_reward_info": point_topics,
                "event_voltage_ranking_topic_reward_info": voltage_topics,
                "background_image_path": texture_struktur(resolved_bg_img),
                "bgm_asset_path": sound_struktur(resolved_bgm),
                "event_mining_top_cell_state_list": cell_states,
                "event_mining_top_like_memer_rows": like_member_rows,
                "event_mining_top_still_cell_master_rows": still_cells,
                "event_mining_top_still_sub_cell_master_rows": still_sub_cells,
                "event_mining_top_animation_cell_master_rows": anim_cells,
                "event_mining_bonus_popup_order_card_mater_rows": bonus_cards,
                "gacha_master_id": active_gacha_id,
                "event_point_master_id": def.event_point_master_id,
                "is_add_new_panel": is_add_new_panel,
                "event_mining_competition_master_rows": comp_rows,
                "event_mining_music_best_score_list": best_scores,
                "selection_amount": def.selection_amount,
                "trade_master_id": active.event_id
            },
            "user_model_diff": model
        }),
        0,
    ))
}

/// `/eventMining/likeEventMiningPanel`
pub fn handle_like_event_mining_panel(
    store: &UserDataStore,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let event_id = req.get("event_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let cell_id = req
        .get("thumbnail_cell_id")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;

    if event_id <= 0 {
        return Ok(json!({ "event_mining_top_cell_state_list": [] }));
    }

    let mut progress = store.get_or_init_event_progress(event_id, user_id)?;
    if cell_id > 0 && !progress.liked_cells.contains(&cell_id) {
        progress.liked_cells.push(cell_id);
        store.save_event_progress(&progress)?;
    }

    let states: Vec<Value> = progress
        .liked_cells
        .iter()
        .map(|&cid| json!({ "thumbnail_cell_id": cid, "is_like": true }))
        .collect();
    Ok(json!({ "event_mining_top_cell_state_list": states }))
}

/// `/eventMiningRanking/fetchEventMiningRanking`
pub fn handle_fetch_event_mining_ranking(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    raw_payload: &str,
) -> Result<(Value, i32)> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let req_event_id = req.get("event_id").and_then(Value::as_i64).unwrap_or(0) as i32;

    let Some(active) = current_visible_active_event(store, locale) else {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MINING_OUT_OF_DATE }),
            1,
        ));
    };
    if active.event_type != EVENT_TYPE1_MINING
        || (req_event_id > 0 && req_event_id != active.event_id)
    {
        return Ok((
            json!({ "recoverable_exception_type": RECOVERABLE_EXCEPTION_TYPE_EVENT_MINING_OUT_OF_DATE }),
            1,
        ));
    }

    let mut pt_ranks = store.list_event_point_rankings(active.event_id, 10_000)?;
    if pt_ranks.is_empty() {
        let progress = store.get_or_init_event_progress(active.event_id, user_id)?;
        let _ = store.save_event_progress(&progress);
        pt_ranks = store.list_event_point_rankings_including_zero(active.event_id, 10_000)?;
    }
    let mut vp_ranks = store.list_event_voltage_rankings(active.event_id, 10_000)?;
    if vp_ranks.is_empty() {
        vp_ranks = store.list_event_voltage_rankings_including_zero(active.event_id, 10_000)?;
    }

    let pt_top_slice = &pt_ranks[..pt_ranks.len().min(EVENT_RANKING_LIMIT)];
    let vp_top_slice = &vp_ranks[..vp_ranks.len().min(EVENT_RANKING_LIMIT)];

    let pt_top = build_event_ranking_cells_json(store, pt_top_slice, "event_mining_ranking_user")?;
    let vp_top = build_event_ranking_cells_json(store, vp_top_slice, "event_mining_ranking_user")?;
    let pt_my =
        build_centered_my_ranking_cells(store, &pt_ranks, user_id, "event_mining_ranking_user")?;
    let vp_my =
        build_centered_my_ranking_cells(store, &vp_ranks, user_id, "event_mining_ranking_user")?;
    let pt_friend =
        build_friend_ranking_cells(store, &pt_ranks, user_id, "event_mining_ranking_user")?;
    let vp_friend =
        build_friend_ranking_cells(store, &vp_ranks, user_id, "event_mining_ranking_user")?;

    Ok((
        json!({
            "point_top_ranking_cells": pt_top,
            "point_my_ranking_cells": pt_my,
            "point_friend_ranking_cells": pt_friend,
            "voltage_top_ranking_cells": vp_top,
            "voltage_my_ranking_cells": vp_my,
            "voltage_friend_ranking_cells": vp_friend,
            "point_ranking_border_info": build_mining_ranking_borders(&pt_ranks, EVENT_RANKING_CATEGORY_POINT),
            "voltage_ranking_border_info": build_mining_ranking_borders(&vp_ranks, EVENT_RANKING_CATEGORY_VOLTAGE)
        }),
        0,
    ))
}

fn eval_grade_index(score: i32, s: i32, a: i32, b: i32, c: i32) -> usize {
    let mut id = 0usize;
    if score < s {
        id += 1;
    }
    if score < a {
        id += 1;
    }
    if score < b {
        id += 1;
    }
    if score < c {
        id += 1;
    }
    id
}

fn base_marathon_ep(consumed_lp: i32, grade_idx: usize) -> i32 {
    match consumed_lp {
        9 => [148, 141, 135, 128, 121][grade_idx],
        10 => [165, 157, 150, 142, 135][grade_idx],
        12 => [243, 234, 225, 216, 207][grade_idx],
        13 => [263, 253, 243, 234, 224][grade_idx],
        15 => [360, 348, 337, 326, 315][grade_idx],
        16 => [384, 372, 360, 348, 336][grade_idx],
        20 => [525, 516, 507, 498, 489][grade_idx],
        lp => (lp.max(5) * 22).max(100),
    }
}

fn base_mining_ep(consumed_lp: i32, grade_idx: usize) -> i32 {
    match consumed_lp {
        9 => [247, 236, 225, 213, 202][grade_idx],
        10 => [275, 262, 250, 237, 225][grade_idx],
        12 => [405, 390, 375, 360, 345][grade_idx],
        13 => [438, 422, 406, 390, 373][grade_idx],
        15 => [600, 581, 562, 543, 525][grade_idx],
        16 => [640, 620, 600, 580, 560][grade_idx],
        20 => [875, 860, 845, 830, 815][grade_idx],
        lp => (lp.max(5) * 35).max(150),
    }
}

fn base_mining_currency(consumed_lp: i32, grade_idx: usize) -> i32 {
    match consumed_lp {
        9 => [247, 236, 225, 213, 202][grade_idx],
        10 => [275, 262, 250, 237, 225][grade_idx],
        12 => [405, 390, 375, 360, 345][grade_idx],
        13 => [438, 422, 406, 390, 373][grade_idx],
        15 => [600, 581, 562, 543, 525][grade_idx],
        16 => [640, 620, 600, 580, 560][grade_idx],
        20 => [875, 860, 845, 830, 815][grade_idx],
        lp => (lp.max(5) * 35).max(150),
    }
}

fn track_mining_competition_score(
    progress: &mut UserEventProgress,
    def: &EventMiningDef,
    live_id: i32,
    diff_id: i32,
    score: i32,
) {
    if score <= 0 || !def.competition_live_ids.contains(&live_id) {
        return;
    }
    let max_per_song = def.selection_amount.max(1) as usize;
    let mut for_song: Vec<EventMiningMusicScore> = progress
        .best_scores
        .iter()
        .filter(|s| s.live_id == live_id)
        .cloned()
        .collect();
    for_song.push(EventMiningMusicScore {
        live_id,
        frame_no: 0,
        live_difficulty_id: diff_id,
        score,
    });
    for_song.sort_by(|a, b| b.score.cmp(&a.score));
    for_song.truncate(max_per_song);
    for (idx, item) in for_song.iter_mut().enumerate() {
        item.frame_no = (idx + 1) as i32;
    }
    progress.best_scores.retain(|s| s.live_id != live_id);
    progress.best_scores.extend(for_song);
    progress
        .best_scores
        .sort_by_key(|s| (s.live_id, s.frame_no));
}

fn newly_opened_story_json(
    locale: &LocaleContext,
    event_id: i32,
    old_points: i32,
    new_points: i32,
    read_story_number: i32,
    thresholds: &[i32; 8],
) -> Option<Value> {
    let old_opened = opened_story_number_for_points(old_points, thresholds);
    let new_opened = opened_story_number_for_points(new_points, thresholds);
    if new_opened <= old_opened || new_opened <= read_story_number {
        return None;
    }
    // Report the earliest newly unlocked unread story (matching Go add_event_point_marathon.go),
    // while `sync_opened_event_stories_to_history` unlocks all chapters up to `new_opened`.
    let target_story_num = (old_opened + 1).max(read_story_number + 1).min(new_opened);
    let story = locale
        .masterdata
        .story_event_stories_by_event
        .get(&event_id)?
        .iter()
        .find(|s| s.story_number == target_story_num)?;
    let preview_img = locale.available_assets.pick_texture(
        Some(&story.detail_thumbnail_path),
        &[
            Some(&story.banner_thumbnail_path),
            event_banner_fallback(locale, event_id),
        ],
    );
    Some(json!({
        "title": locale.dictionary.resolve(&story.title_key),
        "preview_image_asset_path": texture_struktur(preview_img)
    }))
}

/// Applies active Marathon or Mining event point/currency gains during Live Show clear or skip.
/// Returns `Value::Null` if no event is currently playable.
#[allow(clippy::too_many_arguments)]
pub fn apply_active_event_live_result(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    model: &mut UserModel,
    diff_id: i32,
    deck_id: i32,
    score: i32,
    is_skip: bool,
    loop_count: i32,
    use_booster: bool,
) -> Result<Value> {
    let now = Utc::now().timestamp();
    let Some(active) = current_visible_active_event(store, locale) else {
        return Ok(Value::Null);
    };
    if !active.is_playable_at(now) {
        return Ok(Value::Null);
    }

    let Some(ld) = locale.masterdata.live_difficulties.get(&diff_id) else {
        return Ok(Value::Null);
    };
    let effective_score = if is_skip {
        ld.evaluation_s_score
    } else {
        score
    };
    let grade_idx = eval_grade_index(
        effective_score,
        ld.evaluation_s_score,
        ld.evaluation_a_score,
        ld.evaluation_b_score,
        ld.evaluation_c_score,
    );
    let loops = loop_count.max(1);

    let deck_card_ids: Vec<i32> = model
        .user_live_deck_by_id
        .get(&deck_id)
        .or_else(|| {
            model
                .user_live_deck_by_id
                .get(&model.user_status.latest_live_deck_id)
        })
        .map(|d| deck_card_slots(d).into_iter().flatten().collect())
        .unwrap_or_default();

    let mut progress = store.get_or_init_event_progress(active.event_id, user_id)?;
    let old_points = progress.event_point;

    match active.event_type {
        EVENT_TYPE1_MARATHON => {
            let Some(def) = locale.serverdata.events.marathons.get(&active.event_id) else {
                return Ok(Value::Null);
            };
            let card_bonuses = locale
                .masterdata
                .event_marathon_bonus_cards
                .get(&active.event_id);
            let member_bonuses = locale
                .masterdata
                .event_marathon_bonus_members
                .get(&active.event_id);

            let mut deck_bonus_factor = 0i32;
            for &cid in &deck_card_ids {
                if let Some(cb) = card_bonuses.and_then(|m| m.get(&cid)) {
                    let grade = model
                        .user_card_by_card_id
                        .get(&cid)
                        .map(|c| c.grade.clamp(0, 5) as usize)
                        .unwrap_or(0);
                    deck_bonus_factor += cb[grade];
                }
                if let Some(mid) = locale.masterdata.cards.get(&cid).map(|c| c.member_m_id)
                    && let Some(&mb) = member_bonuses.and_then(|m| m.get(&mid))
                {
                    deck_bonus_factor += mb;
                }
            }

            let ep_per_clear = base_marathon_ep(ld.consumed_lp, grade_idx);
            let base_factor = if use_booster { 15_000 } else { 10_000 };
            let base_total = (base_factor * ep_per_clear / 10_000) * loops;
            let bonus_total = (deck_bonus_factor * ep_per_clear / 10_000) * loops;
            let total_gain = base_total + bonus_total;

            if use_booster && cfg.resource_config().consume_misc_items && def.booster_item_id > 0 {
                let owned = model
                    .user_event_marathon_booster_by_id
                    .get(&def.booster_item_id)
                    .and_then(|v| v.get("amount"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0) as i32;
                let spend = loops.min(owned.max(0));
                if spend > 0
                    && let Ok(next_amt) = store.add_content(
                        user_id,
                        Content {
                            content_type: CONTENT_TYPE_EVENT_MARATHON_BOOSTER,
                            content_id: def.booster_item_id,
                            content_amount: -spend,
                        },
                    )
                {
                    crate::content::sync_content_into_model(
                        model,
                        CONTENT_TYPE_EVENT_MARATHON_BOOSTER,
                        def.booster_item_id,
                        next_amt,
                    );
                }
            }

            progress.event_point = progress.event_point.saturating_add(total_gain);

            // Grant every newly crossed point reward tier.
            let mut getted_rewards: Vec<Value> = Vec::new();
            for tier in &def.point_rewards {
                if tier.required_point > old_points
                    && tier.required_point <= progress.event_point
                    && let Some(contents) = def.reward_groups.get(&tier.reward_group_id)
                {
                    for c in contents {
                        let _ = grant_content(
                            store,
                            locale,
                            user_id,
                            model,
                            Content {
                                content_type: c.content_type,
                                content_id: c.content_id,
                                content_amount: c.content_amount,
                            },
                        );
                        getted_rewards.push(json!({
                            "reward_content": content_json(c.content_type, c.content_id, c.content_amount),
                            "required_point": tier.required_point,
                            "is_start_loop_reward": false
                        }));
                    }
                }
            }

            let next_point_reward = def
                .point_rewards
                .iter()
                .find(|t| t.required_point > progress.event_point)
                .and_then(|t| {
                    let c = def.reward_groups.get(&t.reward_group_id)?.first()?;
                    Some(json!({
                        "reward_content": content_json(c.content_type, c.content_id, c.content_amount),
                        "required_point": t.required_point,
                        "is_start_loop_reward": false
                    }))
                });

            let opened_story = newly_opened_story_json(
                locale,
                active.event_id,
                old_points,
                progress.event_point,
                progress.read_story_number,
                &MARATHON_STORY_POINTS,
            );

            store.save_event_progress(&progress)?;
            sync_active_event_into_user_model(store, locale, user_id, model);
            let _ = crate::missions::sync_user_missions_with_event(
                locale,
                model,
                Some(active.event_id),
            );

            let logo_img = locale.available_assets.pick_texture(
                def.title_image_path.as_deref(),
                &[event_banner_fallback(locale, active.event_id)],
            );

            Ok(json!({
                "event_id": active.event_id,
                "event_type": EVENT_TYPE1_MARATHON,
                "event_logo_asset_path": texture_struktur(logo_img),
                "receive_point": {
                    "point": base_total,
                    "bonus_param": base_factor
                },
                "total_point": {
                    "point": progress.event_point,
                    "bonus_param": 10_000
                },
                "bonus_point": {
                    "point": bonus_total,
                    "bonus_param": deck_bonus_factor
                },
                "opened_event_story": opened_story,
                "live_event_drop_item_info": null,
                "point_reward": {
                    "next_point_reward": next_point_reward,
                    "getted_point_rewards": getted_rewards
                },
                "is_start_loop_reward": false
            }))
        }
        EVENT_TYPE1_MINING => {
            let Some(def) = locale.serverdata.events.minings.get(&active.event_id) else {
                return Ok(Value::Null);
            };
            let card_bonuses = locale
                .masterdata
                .event_mining_bonus_cards
                .get(&active.event_id);
            let mut deck_bonus_factor = 0i32;
            for &cid in &deck_card_ids {
                if let Some(cb) = card_bonuses.and_then(|m| m.get(&cid)) {
                    let grade = model
                        .user_card_by_card_id
                        .get(&cid)
                        .map(|c| c.grade.clamp(0, 5) as usize)
                        .unwrap_or(0);
                    deck_bonus_factor += cb[grade];
                }
            }

            let ep_total = base_mining_ep(ld.consumed_lp, grade_idx) * loops;
            let base_currency = base_mining_currency(ld.consumed_lp, grade_idx);
            let currency_base_total = base_currency * loops;
            let currency_with_bonus_total =
                (base_currency * (10_000 + deck_bonus_factor) / 10_000) * loops;
            let currency_bonus_total = (currency_with_bonus_total - currency_base_total).max(0);

            let _ = grant_content(
                store,
                locale,
                user_id,
                model,
                Content {
                    content_type: CONTENT_TYPE_EXCHANGE_EVENT_POINT,
                    content_id: def.event_point_master_id,
                    content_amount: currency_base_total + currency_bonus_total,
                },
            );

            progress.event_point = progress.event_point.saturating_add(ep_total);
            if !is_skip {
                track_mining_competition_score(&mut progress, def, ld.live_id, diff_id, score);
            }

            let opened_story = newly_opened_story_json(
                locale,
                active.event_id,
                old_points,
                progress.event_point,
                progress.read_story_number,
                &MINING_STORY_POINTS,
            );

            store.save_event_progress(&progress)?;
            sync_active_event_into_user_model(store, locale, user_id, model);
            let _ = crate::missions::sync_user_missions_with_event(
                locale,
                model,
                Some(active.event_id),
            );

            let standard_drops = vec![content_json(
                CONTENT_TYPE_EXCHANGE_EVENT_POINT,
                def.event_point_master_id,
                currency_base_total,
            )];
            let bonus_drops = if currency_bonus_total > 0 {
                vec![content_json(
                    CONTENT_TYPE_EXCHANGE_EVENT_POINT,
                    def.event_point_master_id,
                    currency_bonus_total,
                )]
            } else {
                Vec::new()
            };

            let logo_img = locale.available_assets.pick_texture(
                Some(&def.title_image_path),
                &[event_banner_fallback(locale, active.event_id)],
            );

            Ok(json!({
                "event_id": active.event_id,
                "event_type": EVENT_TYPE1_MINING,
                "event_logo_asset_path": texture_struktur(logo_img),
                "receive_point": {
                    "point": ep_total,
                    "bonus_param": 10_000
                },
                "total_point": {
                    "point": progress.event_point,
                    "bonus_param": 10_000
                },
                "bonus_point": {
                    "point": 0,
                    "bonus_param": 0
                },
                "opened_event_story": opened_story,
                "live_event_drop_item_info": {
                    "bonus_rate": deck_bonus_factor,
                    "is_send_to_present_box": false,
                    "live_event_drop_contents": [{
                        "standard_drops": standard_drops,
                        "bonus_drops": bonus_drops
                    }]
                },
                "point_reward": null,
                "is_start_loop_reward": false
            }))
        }
        _ => Ok(Value::Null),
    }
}

/// Appends the active Event Mining Exchange Shop trade into `/trade/fetchTrade`.
pub fn append_active_event_trades(
    store: &UserDataStore,
    locale: &LocaleContext,
    user_id: i32,
    trades: &mut Vec<Value>,
) -> Result<()> {
    let Some(active) = current_visible_active_event(store, locale) else {
        return Ok(());
    };
    if active.event_type != EVENT_TYPE1_MINING {
        return Ok(());
    }
    let Some(def) = locale.serverdata.events.minings.get(&active.event_id) else {
        return Ok(());
    };
    let progress = store.get_or_init_event_progress(active.event_id, user_id)?;
    let banner = locale.available_assets.pick_texture(
        locale
            .masterdata
            .story_event_banners
            .get(&active.event_id)
            .map(String::as_str),
        &[],
    );
    let icon = locale.available_assets.pick_texture(
        locale
            .masterdata
            .exchange_event_point_icons
            .get(&def.event_point_master_id)
            .map(String::as_str),
        &[banner],
    );

    let products: Vec<Value> = def
        .trade_products
        .iter()
        .map(|p| {
            let traded_count = progress
                .trade_counts
                .get(&p.product_id)
                .copied()
                .unwrap_or(0);
            json!({
                "product_id": p.product_id,
                "trade_id": active.event_id,
                "source_amount": p.source_amount,
                "stock_amount": p.stock_amount,
                "traded_count": traded_count,
                "contents": [content_json(
                    p.content.content_type,
                    p.content.content_id,
                    p.content.content_amount
                )]
            })
        })
        .collect();

    trades.push(json!({
        "trade_id": active.event_id,
        "trade_type": 1,
        "banner_image_path": texture_struktur(banner),
        "source_content_type": CONTENT_TYPE_EXCHANGE_EVENT_POINT,
        "source_content_id": def.event_point_master_id,
        "source_thumbnail_asset_path": texture_struktur(icon),
        "start_at": active.start_at,
        "end_at": active.end_at,
        "reset_at": null,
        "monthly_reset": false,
        "products": products
    }));
    Ok(())
}

/// Executes a trade against the active Event Mining Exchange Shop if `product_id` belongs to it.
/// Returns `Ok(Some(in_present_box))` when handled as an event trade, or `Ok(None)` for normal trades.
pub fn try_execute_active_event_trade(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    model: &mut UserModel,
    product_id: i32,
    trade_count: i32,
) -> Result<Option<bool>> {
    let Some(active) = current_visible_active_event(store, locale) else {
        return Ok(None);
    };
    if active.event_type != EVENT_TYPE1_MINING {
        return Ok(None);
    }
    let Some(def) = locale.serverdata.events.minings.get(&active.event_id) else {
        return Ok(None);
    };
    let Some(prod) = def
        .trade_products
        .iter()
        .find(|p| p.product_id == product_id)
    else {
        return Ok(None);
    };

    let mut progress = store.get_or_init_event_progress(active.event_id, user_id)?;
    let count = if prod.content.content_type == CONTENT_TYPE_CARD {
        1
    } else {
        trade_count.max(1)
    };
    let traded = progress.trade_counts.entry(product_id).or_insert(0);
    *traded = traded.saturating_add(count);
    store.save_event_progress(&progress)?;

    let mut in_present_box = false;
    if prod.content.content_type == CONTENT_TYPE_CARD {
        store.add_present(
            user_id,
            Content {
                content_type: prod.content.content_type,
                content_id: prod.content.content_id,
                content_amount: prod.content.content_amount,
            },
            "Event Exchange Shop",
            30,
        )?;
        in_present_box = true;
    } else {
        grant_content(
            store,
            locale,
            user_id,
            model,
            Content {
                content_type: prod.content.content_type,
                content_id: prod.content.content_id,
                content_amount: prod.content.content_amount.saturating_mul(count),
            },
        )?;
    }

    if cfg.resource_config().consume_exchange_currency {
        let cost = prod.source_amount.saturating_mul(count);
        let next_amt = store.add_content(
            user_id,
            Content {
                content_type: CONTENT_TYPE_EXCHANGE_EVENT_POINT,
                content_id: def.event_point_master_id,
                content_amount: -cost,
            },
        )?;
        model
            .user_exchange_event_point_by_id
            .insert(def.event_point_master_id, json!({ "amount": next_amt }));
    }

    Ok(Some(in_present_box))
}

/// Injects native in-game Exchange Shop offers to purchase or renew the All Stars Pass (30 days
/// + 1 month Membership tier progression + Veteran Bonuses + All Stars Pass Scouting Ticket #9034)
/// using verified `m_trade` / `m_trade_product` IDs:
/// - Gold Exchange (`trade_id = 1200`, `product_id = 1200094`)
/// - Member Coin Renewal (`trade_id = 40001`, `product_id = 40001001`)
pub fn inject_subscription_pass_trades(
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    trades: &mut Vec<Value>,
) {
    let gold_price = cfg.subscription_gold_price.max(1);
    let coin_price = cfg.subscription_coin_price.max(1);

    let pass_gold_product = json!({
        "product_id": TRADE_PRODUCT_PASS_GOLD,
        "trade_id": TRADE_PRODUCT_PASS_GOLD,
        "source_amount": gold_price,
        "stock_amount": null,
        "traded_count": 0,
        "contents": [content_json(CONTENT_TYPE_GACHA_TICKET, ALL_STARS_PASS_TICKET_ID, 1)]
    });

    if let Some(gold_trade) = trades
        .iter_mut()
        .find(|t| t.get("trade_id").and_then(Value::as_i64) == Some(TRADE_ID_PASS_GOLD as i64))
        && let Some(products) = gold_trade.get_mut("products").and_then(Value::as_array_mut)
    {
        products.retain(|p| {
            p.get("product_id").and_then(Value::as_i64) != Some(TRADE_PRODUCT_PASS_GOLD as i64)
        });
        products.insert(0, pass_gold_product);
    }

    trades.retain(|t| {
        t.get("trade_id").and_then(Value::as_i64) != Some(TRADE_ID_PASS_MEMBER_COIN as i64)
    });
    let banner = locale
        .available_assets
        .pick_texture(Some(">m'"), &[Some("/yf")]);
    let icon = locale
        .available_assets
        .pick_texture(Some("j3A"), &[banner]);
    trades.push(json!({
        "trade_id": TRADE_ID_PASS_MEMBER_COIN,
        "banner_image_path": texture_struktur(banner),
        "source_content_type": CONTENT_TYPE_SUBSCRIPTION_COIN,
        "source_content_id": 0,
        "source_thumbnail_asset_path": texture_struktur(icon),
        "start_at": 1_569_456_000,
        "end_at": null,
        "reset_at": null,
        "monthly_reset": false,
        "products": [{
            "product_id": TRADE_PRODUCT_PASS_MEMBER_COIN,
            "trade_id": TRADE_PRODUCT_PASS_MEMBER_COIN,
            "source_amount": coin_price,
            "stock_amount": null,
            "traded_count": 0,
            "contents": [content_json(CONTENT_TYPE_GACHA_TICKET, ALL_STARS_PASS_TICKET_ID, 1)]
        }]
    }));
}

/// Handles purchasing or renewing the All Stars Pass from the Exchange Shop via Gold (`1200094`)
/// or Member Coins (`40001001`). Returns `Ok(Some(in_present_box))` when handled, or `Ok(None)`
/// for all other trade products.
pub fn try_execute_subscription_pass_trade(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    model: &mut UserModel,
    product_id: i32,
    trade_count: i32,
) -> Result<Option<bool>> {
    let months = trade_count.clamp(1, 12);
    match product_id {
        TRADE_PRODUCT_PASS_GOLD => {
            let total_cost = cfg.subscription_gold_price.max(1).saturating_mul(months);
            if model.user_status.game_money < total_cost {
                return Ok(Some(false));
            }
            model.user_status.game_money -= total_cost;
        }
        TRADE_PRODUCT_PASS_MEMBER_COIN => {
            let total_cost = cfg.subscription_coin_price.max(1).saturating_mul(months);
            if model.user_status.subscription_coin < total_cost {
                return Ok(Some(false));
            }
            model.user_status.subscription_coin -= total_cost;
        }
        _ => return Ok(None),
    }

    grant_content(
        store,
        locale,
        user_id,
        model,
        Content {
            content_type: CONTENT_TYPE_GACHA_TICKET,
            content_id: ALL_STARS_PASS_TICKET_ID,
            content_amount: months,
        },
    )?;

    let is_auto = cfg.subscription_mode == SubscriptionMode::FreeAuto;
    let summary =
        store.extend_user_subscription_in_model(locale, user_id, model, months, is_auto, true)?;
    Ok(Some(summary.veteran_bonuses_sent > 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::dispatch_rpc;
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
    fn song_ranking_records_live_clears_backfills_existing_scores_and_returns_deck() {
        let Some((locale, rsa)) = load_test_env() else {
            return;
        };
        let cfg = RuntimeConfig::default();
        let db_path =
            std::env::temp_dir().join(format!("test_song_ranking_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).expect("open userdata");
        let (uid1, _) = store
            .create_new_account(&locale, &cfg, None, "PASS1111")
            .expect("create user 1");
        let (uid2, _) = store
            .create_new_account(&locale, &cfg, None, "PASS2222")
            .expect("create user 2");
        let backup_dir = std::env::temp_dir();

        // Simulate uid2 already having cleared Snow halation Beginner (10001101) before ranking existed.
        let (mut m2, p2) = store.load_user_model(uid2).unwrap().unwrap();
        m2.user_live_difficulty_by_difficulty_id.insert(
            10001101,
            UserLiveDifficulty {
                live_difficulty_id: 10001101,
                clear_count: 1,
                play_count: 1,
                max_score: 450_000,
                max_combo: 50,
                ..Default::default()
            },
        );
        store.save_user_model(uid2, &m2, &p2).unwrap();

        // Simulate uid1 finishing a live show with a higher score (725,000).
        let _ = dispatch_rpc(
            "/live/start",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid1),
            1,
            r#"{"live_difficulty_id":10001101,"deck_id":1,"is_auto_play":false}"#,
        )
        .expect("live start");
        let _ = dispatch_rpc(
            "/live/finish",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid1),
            2,
            r#"{"live_score":{"current_score":725000,"max_combo":88,"remaining_stamina":5000},"live_finish_status":1}"#,
        )
        .expect("live finish");

        let ranking = dispatch_rpc(
            "/voltageRanking/getVoltageRanking",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid1),
            3,
            r#"{"live_difficulty_id":10001101}"#,
        )
        .expect("getVoltageRanking");
        let cells = ranking.body["voltage_ranking_cells"].as_array().unwrap();
        assert_eq!(
            cells.len(),
            2,
            "expected both fresh clear and backfilled clear"
        );
        assert_eq!(cells[0]["order"], 1);
        assert_eq!(cells[0]["voltage_point"], 725_000);
        assert_eq!(cells[0]["voltage_ranking_user"]["user_id"], uid1);
        assert_eq!(cells[1]["order"], 2);
        assert_eq!(cells[1]["voltage_point"], 450_000);
        assert_eq!(cells[1]["voltage_ranking_user"]["user_id"], uid2);

        let deck_resp = dispatch_rpc(
            "/voltageRanking/getVoltageRankingDeck",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid2),
            4,
            &json!({ "live_difficulty_id": 10001101, "user_id": uid1 }).to_string(),
        )
        .expect("getVoltageRankingDeck");
        assert_eq!(deck_resp.body["user"]["user_id"], uid1);
        let cards = deck_resp.body["deck_detail"]["deck"]["cards"]
            .as_array()
            .unwrap();
        assert_eq!(cards.len(), 9);
        assert_eq!(
            cards[0]["additional_passive_skill_ids"]
                .as_array()
                .unwrap()
                .len(),
            9
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn triggers_real_marathon_and_mining_events_end_to_end() {
        let Some((locale, rsa)) = load_test_env() else {
            return;
        };
        assert!(
            locale.serverdata.events.marathons.contains_key(&30001),
            "expected Marathon event 30001 (Secret Party!) loaded from assets/event"
        );
        assert!(
            locale.serverdata.events.minings.contains_key(&31005),
            "expected Mining event 31005 loaded from assets/event"
        );

        let cfg = RuntimeConfig::default();
        let db_path =
            std::env::temp_dir().join(format!("test_live_events_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).expect("open userdata");
        let (uid, _) = store
            .create_new_account(&locale, &cfg, None, "EVPASS1234")
            .expect("create user");
        let backup_dir = std::env::temp_dir();

        // 1. Trigger Marathon event #30001 (Secret Party!)
        let marathon_cfg = ActiveEventConfig::start_now(30001, EVENT_TYPE1_MARATHON, 86_400, 3_600);
        store.set_active_event(&marathon_cfg).unwrap();

        let boot = dispatch_rpc(
            "/bootstrap/fetchBootstrap",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            1,
            r#"{"bootstrap_fetch_types":[1,2]}"#,
        )
        .expect("bootstrap");
        assert_eq!(
            boot.body["fetch_bootstrap_pickup_info_response"]["active_event"]["event_id"],
            30001
        );
        assert_eq!(
            boot.body["fetch_bootstrap_pickup_info_response"]["active_event"]["event_type"],
            EVENT_TYPE1_MARATHON
        );

        let m_top = dispatch_rpc(
            "/eventMarathon/fetchEventMarathon",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            2,
            r#"{"event_id":30001}"#,
        )
        .expect("fetchEventMarathon");
        assert_eq!(m_top.response_type, 0);
        assert_eq!(m_top.body["event_marathon_top_status"]["event_id"], 30001);
        assert!(
            !m_top.body["event_marathon_top_status"]["story_status"]["stories"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        // Clear a live show -> earns Marathon event points & returns active_event_result!
        let _ = dispatch_rpc(
            "/live/start",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            3,
            r#"{"live_difficulty_id":10001101,"deck_id":1,"is_auto_play":false}"#,
        )
        .unwrap();
        let fin = dispatch_rpc(
            "/live/finish",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            4,
            r#"{"live_score":{"current_score":500000,"max_combo":50,"remaining_stamina":4000},"live_finish_status":1}"#,
        )
        .unwrap();
        assert_eq!(
            fin.body["live_result"]["active_event_result"]["event_id"],
            30001
        );
        let earned_ep = fin.body["live_result"]["active_event_result"]["total_point"]["point"]
            .as_i64()
            .unwrap_or(0);
        assert!(earned_ep > 0, "expected Marathon EP > 0 after live clear");

        let m_rank = dispatch_rpc(
            "/eventMarathonRanking/fetchEventMarathonRanking",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            5,
            r#"{"event_id":30001}"#,
        )
        .unwrap();
        assert_eq!(m_rank.response_type, 0);
        assert_eq!(
            m_rank.body["top_ranking_cells"].as_array().unwrap().len(),
            1
        );

        // 2. Switch live to Mining event #31005
        let mining_cfg = ActiveEventConfig::start_now(31005, EVENT_TYPE1_MINING, 86_400, 3_600);
        store.set_active_event(&mining_cfg).unwrap();

        let n_top = dispatch_rpc(
            "/eventMining/fetchEventMining",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            6,
            r#"{"event_id":31005}"#,
        )
        .unwrap();
        assert_eq!(n_top.response_type, 0);
        assert_eq!(n_top.body["event_mining_top_status"]["event_id"], 31005);
        assert_eq!(
            n_top.body["event_mining_top_status"]["trade_master_id"],
            31005
        );

        let trades = dispatch_rpc(
            "/trade/fetchTrade",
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
        .unwrap();
        assert!(
            trades.body["trades"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["trade_id"] == 31005),
            "expected active Mining Exchange Shop trade #31005 in /trade/fetchTrade"
        );

        let like = dispatch_rpc(
            "/eventMining/likeEventMiningPanel",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            8,
            r#"{"event_id":31005,"thumbnail_cell_id":3100517}"#,
        )
        .unwrap();
        assert_eq!(
            like.body["event_mining_top_cell_state_list"][0]["thumbnail_cell_id"],
            3100517
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn all_28_official_events_emit_only_existing_client_assets() {
        let Some((locale, rsa)) = load_test_env() else {
            return;
        };
        assert!(
            locale.available_assets.loaded,
            "expected EOS GL asset_a_en.db to be indexed for client asset safety"
        );
        assert!(
            !locale.available_assets.has_texture("DvP"),
            "EOS GL asset_a_en.db should not contain pre-EOS DvP texture"
        );
        assert!(
            !locale.available_assets.has_texture(":Y"),
            "on-demand story pack texture :Y (7d2sna) must be excluded from main-package index"
        );
        assert!(
            !locale.available_assets.has_sound("bgm_0002"),
            "on-demand story pack sound bgm_0002 (wxdy1a/lcii3p) must be excluded from main-package index"
        );
        assert!(
            locale.available_assets.has_texture("}Oa"),
            "main-package full-screen event background }}Oa must be available"
        );
        assert!(
            locale.available_assets.has_sound("bgm_0018"),
            "main-package fallback bgm_0018 must be available"
        );

        let db_path = std::env::temp_dir().join(format!(
            "idolfestive_all_events_assets_test_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).unwrap();
        let cfg = RuntimeConfig::default();
        let backup_dir = std::env::temp_dir();

        let (uid, _) = store
            .create_new_account(&locale, &cfg, None, "ASSETCHK12")
            .unwrap();
        let summaries = locale.serverdata.events.ordered_summaries(
            &locale.language,
            &locale.dictionary,
            &locale.masterdata,
        );
        assert_eq!(summaries.len(), 28);

        fn verify_asset_refs(val: &Value, locale: &LocaleContext, event_id: i32, path: &str) {
            match val {
                Value::Object(map) => {
                    for (k, v) in map {
                        let next = format!("{}.{}", path, k);
                        if let Some(inner_v) = v.get("v").and_then(Value::as_str) {
                            if k.contains("bgm") || k.contains("sound") {
                                assert!(
                                    locale.available_assets.has_sound(inner_v),
                                    "event #{} emitted missing client sound {:?} at {}",
                                    event_id,
                                    inner_v,
                                    next
                                );
                            } else if k.contains("movie") {
                                assert!(
                                    locale.available_assets.has_movie(inner_v),
                                    "event #{} emitted missing client movie {:?} at {}",
                                    event_id,
                                    inner_v,
                                    next
                                );
                            } else if k.contains("image")
                                || k.contains("thumbnail")
                                || k.contains("name_top")
                                || k.contains("name_bottom")
                                || k.contains("picture")
                                || k.contains("logo")
                                || k.contains("banner")
                            {
                                assert!(
                                    locale.available_assets.has_texture(inner_v),
                                    "event #{} emitted missing client texture {:?} at {}",
                                    event_id,
                                    inner_v,
                                    next
                                );
                            }
                        } else {
                            verify_asset_refs(v, locale, event_id, &next);
                        }
                    }
                }
                Value::Array(arr) => {
                    for (idx, item) in arr.iter().enumerate() {
                        verify_asset_refs(item, locale, event_id, &format!("{}[{}]", path, idx));
                    }
                }
                _ => {}
            }
        }

        for s in &summaries {
            let ev_cfg = ActiveEventConfig::start_now(s.event_id, s.event_type, 86_400, 3_600);
            store.set_active_event(&ev_cfg).unwrap();
            let ep = if s.event_type == EVENT_TYPE1_MARATHON {
                "/eventMarathon/fetchEventMarathon"
            } else {
                "/eventMining/fetchEventMining"
            };
            let payload = format!(r#"{{"event_id":{}}}"#, s.event_id);
            let resp = dispatch_rpc(
                ep,
                &store,
                &locale,
                &cfg,
                &rsa,
                &backup_dir,
                None,
                Some(uid),
                10,
                &payload,
            )
            .unwrap();
            assert_eq!(
                resp.response_type, 0,
                "event #{} ({}) failed fetch",
                s.event_id, s.name
            );
            verify_asset_refs(&resp.body, &locale, s.event_id, ep);

            // Confirm required top-level assets are always non-null and in package_key='main'.
            let top = if s.event_type == EVENT_TYPE1_MARATHON {
                &resp.body["event_marathon_top_status"]
            } else {
                &resp.body["event_mining_top_status"]
            };
            assert!(
                top["title_image_path"]["v"].as_str().is_some(),
                "event #{} missing title_image_path",
                s.event_id
            );
            assert!(
                top["background_image_path"]["v"].as_str().is_some(),
                "event #{} missing background_image_path",
                s.event_id
            );
            assert!(
                top["bgm_asset_path"]["v"].as_str().is_some(),
                "event #{} missing bgm_asset_path",
                s.event_id
            );

            // Specifically confirm #30001 (Secret Party!) replaces on-demand :Y / bgm_0002 with main-package }Oa / bgm_0018.
            if s.event_id == 30001 {
                assert_eq!(top["title_image_path"]["v"], "?0=");
                assert_eq!(top["background_image_path"]["v"], "}Oa");
                assert_eq!(top["bgm_asset_path"]["v"], "bgm_0018");
                assert_eq!(top["board_status"]["board_base_image_path"]["v"], "+6I");
                assert_eq!(top["board_status"]["board_deco_image_path"]["v"], "br{");
            }

            // Specifically confirm #30018 (Night Lights) replaced missing DvP with valid official banner sx(.
            if s.event_id == 30018 {
                assert_eq!(top["title_image_path"]["v"], "sx(");
                assert_eq!(top["background_image_path"]["v"], "}Oa");
                assert_eq!(top["bgm_asset_path"]["v"], "bgm_0018");
            }

            // For Mining events, also validate the injected Exchange Shop assets in /trade/fetchTrade.
            if s.event_type == EVENT_TYPE1_MINING {
                let trade_resp = dispatch_rpc(
                    "/trade/fetchTrade",
                    &store,
                    &locale,
                    &cfg,
                    &rsa,
                    &backup_dir,
                    None,
                    Some(uid),
                    11,
                    "{}",
                )
                .unwrap();
                let ev_trade = trade_resp.body["trades"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["trade_id"] == s.event_id)
                    .expect("expected active mining event trade");
                verify_asset_refs(ev_trade, &locale, s.event_id, "/trade/fetchTrade");
            }

            // Validate the dynamically generated Event Pick-Up Scouting banner in /gacha/fetchGachaMenu.
            let gacha_menu = dispatch_rpc(
                "/gacha/fetchGachaMenu",
                &store,
                &locale,
                &cfg,
                &rsa,
                &backup_dir,
                None,
                Some(uid),
                12,
                "{}",
            )
            .unwrap();
            let expected_gid = EVENT_GACHA_ID_BASE + s.event_id;
            let ev_gacha = gacha_menu.body["gacha_list"]
                .as_array()
                .unwrap()
                .iter()
                .find(|g| g["gacha_master_id"] == expected_gid)
                .unwrap_or_else(|| {
                    panic!(
                        "expected dynamic Event Scouting banner #{} for event #{}",
                        expected_gid, s.event_id
                    )
                });
            verify_asset_refs(ev_gacha, &locale, s.event_id, "/gacha/fetchGachaMenu");
        }

        // Also validate all official standalone limited presets.
        let now = Utc::now().timestamp();
        for preset in idolfestive_userdata::custom_gacha_presets() {
            store
                .upsert_custom_gacha_banner(idolfestive_userdata::CustomGachaBannerConfig {
                    gacha_master_id: 0,
                    title: preset.title.to_string(),
                    banner_kind: preset.banner_kind.to_string(),
                    banner_image_asset: preset.banner_image_asset.to_string(),
                    featured_card_ids: preset.featured_card_ids.to_vec(),
                    start_at: now - 60,
                    end_at: now + 86_400,
                    enabled: true,
                })
                .unwrap();
        }
        let preset_menu = dispatch_rpc(
            "/gacha/fetchGachaMenu",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            13,
            "{}",
        )
        .unwrap();
        for g in preset_menu.body["gacha_list"].as_array().unwrap() {
            verify_asset_refs(g, &locale, 0, "/gacha/fetchGachaMenu(presets)");
        }

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn event_ranking_payout_story_sync_missions_boosters_and_dynamic_gacha_end_to_end() {
        let Some((locale, rsa)) = load_test_env() else {
            return;
        };
        let cfg = RuntimeConfig::default();
        let db_path = std::env::temp_dir().join(format!(
            "idolfestive_full_event_features_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).unwrap();
        let backup_dir = std::env::temp_dir();

        let (uid, _) = store
            .create_new_account(&locale, &cfg, None, "EVFULL1234")
            .unwrap();
        // Mark tutorial finished so missions activate cleanly.
        let (mut m, p) = store.load_user_model(uid).unwrap().unwrap();
        m.user_status.tutorial_phase = TUTORIAL_PHASE_TUTORIAL_END;
        store.save_user_model(uid, &m, &p).unwrap();

        // Start Secret Party! (#30001)
        let ev_cfg = ActiveEventConfig::start_now(30001, EVENT_TYPE1_MARATHON, 86_400, 3_600);
        store.set_active_event(&ev_cfg).unwrap();

        // 1. Opening Event Ranking at 0P should still show the participant instead of an empty list.
        let rank0 = dispatch_rpc(
            "/eventMarathonRanking/fetchEventMarathonRanking",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            1,
            r#"{"event_id":30001}"#,
        )
        .unwrap();
        assert_eq!(rank0.response_type, 0);
        assert_eq!(
            rank0.body["top_ranking_cells"].as_array().unwrap().len(),
            1,
            "expected participant visible in ranking even at 0P"
        );

        // 2. Fetching Event Top should unlock Episode 1 in user_story_event_history_by_id,
        //    grant 10x starter Cheer Light A (15001), and expose real gacha_master_id = 930001.
        let m_top = dispatch_rpc(
            "/eventMarathon/fetchEventMarathon",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            2,
            r#"{"event_id":30001}"#,
        )
        .unwrap();
        assert_eq!(
            m_top.body["event_marathon_top_status"]["gacha_master_id"],
            EVENT_GACHA_ID_BASE + 30001
        );
        let (after_top_model, _) = store.load_user_model(uid).unwrap().unwrap();
        assert!(
            after_top_model
                .user_story_event_history_by_id
                .get(&1)
                .is_some(),
            "expected Secret Party Episode 1 synced to Reread Event Episode history"
        );
        let cheer_amt = after_top_model
            .user_event_marathon_booster_by_id
            .get(&15001)
            .and_then(|v| v.get("amount"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        assert_eq!(cheer_amt, STARTER_MARATHON_BOOSTER_AMOUNT as i64);

        // 3. Official Secret Party! missions (110000008, 400100101, 400100102) appear in /mission/fetchMission.
        let missions_resp = dispatch_rpc(
            "/mission/fetchMission",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            3,
            "{}",
        )
        .unwrap();
        let mission_ids: Vec<i64> = missions_resp.body["mission_master_id_list"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        assert!(
            mission_ids.contains(&110000008) && mission_ids.contains(&400100101),
            "expected official Secret Party event missions active in /mission/fetchMission"
        );

        // 4. Clear a Live Show -> earns EP, updates 1-50 small-server border, and enables Ranking Reward payout (Event UR Honoka 400013001!).
        let _ = dispatch_rpc(
            "/live/start",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            4,
            r#"{"live_difficulty_id":10001101,"deck_id":1,"is_auto_play":false}"#,
        )
        .unwrap();
        let _ = dispatch_rpc(
            "/live/finish",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            5,
            r#"{"live_score":{"current_score":500000,"max_combo":50,"remaining_stamina":4000},"live_finish_status":1}"#,
        )
        .unwrap();

        let rank1 = dispatch_rpc(
            "/eventMarathonRanking/fetchEventMarathonRanking",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            6,
            r#"{"event_id":30001}"#,
        )
        .unwrap();
        let border_1_50 = rank1.body["ranking_border_info"][0]["ranking_border_point"]
            .as_i64()
            .unwrap_or(0);
        assert!(
            border_1_50 > 0,
            "expected 1-50 border on small server to reflect live score > 0"
        );

        // Payout ranking rewards -> Event UR Honoka (400013001) lands in Present Box, idempotent on second call!
        let payout = store
            .distribute_active_event_ranking_rewards(&locale, true)
            .unwrap()
            .expect("expected payout summary");
        assert_eq!(payout.rewarded_users, 1);
        assert!(!payout.already_distributed);
        let presents = store.list_presents(uid).unwrap();
        assert!(
            presents
                .iter()
                .any(|p| p.content_type == CONTENT_TYPE_CARD && p.content_id == 400013001),
            "expected Event UR Honoka (400013001) delivered to Present Box"
        );
        let payout_again = store
            .distribute_active_event_ranking_rewards(&locale, true)
            .unwrap()
            .unwrap();
        assert!(payout_again.already_distributed);

        // 5. Pull 10 cards from dynamic Event Pick-Up Scouting (#930001, UR Guaranteed variant 9300013)
        //    and verify 10 cards returned + UR guaranteed on slot #10!
        let draw_resp = dispatch_rpc(
            "/gacha/draw",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            7,
            &json!({
                "gacha_master_id": EVENT_GACHA_ID_BASE + 30001,
                "gacha_draw_master_id": (EVENT_GACHA_ID_BASE + 30001) * 10 + 3
            })
            .to_string(),
        )
        .unwrap();
        let drawn = draw_resp.body["result_cards"].as_array().unwrap();
        assert_eq!(drawn.len(), 10);
        let last_cid = drawn[9]["card_master_id"].as_i64().unwrap() as i32;
        assert_eq!(
            locale.masterdata.cards[&last_cid].card_rarity_type, 30,
            "expected slot 10 of UR-guaranteed event gacha draw to be a UR"
        );
        assert_eq!(drawn[9]["gacha_lot_type"], GACHA_LOT_TYPE_ASSURANCE);

        // 6. Launch Pick-Up Preset ("Twilight Demon Yoshiko & Eli") and verify it appears in /gacha/fetchGachaMenu and draws cleanly.
        let td = idolfestive_userdata::custom_gacha_presets().remove(0);
        let now = Utc::now().timestamp();
        let saved_custom = store
            .upsert_custom_gacha_banner(idolfestive_userdata::CustomGachaBannerConfig {
                gacha_master_id: 0,
                title: td.title.to_string(),
                banner_kind: td.banner_kind.to_string(),
                banner_image_asset: td.banner_image_asset.to_string(),
                featured_card_ids: td.featured_card_ids.to_vec(),
                start_at: now - 60,
                end_at: now + 86_400,
                enabled: true,
            })
            .unwrap();
        let menu = dispatch_rpc(
            "/gacha/fetchGachaMenu",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            8,
            "{}",
        )
        .unwrap();
        assert!(
            menu.body["gacha_list"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["gacha_master_id"] == saved_custom.gacha_master_id),
            "expected custom Twilight Demon Pick-Up banner in /gacha/fetchGachaMenu"
        );

        // 7. Verify Home bootstrap places wide banners in top-left `fetch_bootstrap_banner_response`
        //    and ONLY compact transparent Scouting logos in bottom-right `appeal_gachas`.
        let boot = dispatch_rpc(
            "/bootstrap/fetchBootstrap",
            &store,
            &locale,
            &cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            9,
            r#"{"bootstrap_fetch_types":[1,2]}"#,
        )
        .unwrap();
        let home_banners = boot.body["fetch_bootstrap_banner_response"]["banners"]
            .as_array()
            .unwrap();
        assert!(
            home_banners.len() >= 3,
            "expected active event + scouting banners in top-left Home carousel"
        );
        assert_eq!(home_banners[0]["banner_master_id"], 30001);
        assert_eq!(home_banners[0]["banner_type"], BANNER_TYPE_EVENT);
        assert_eq!(home_banners[0]["transition_id"], SCENE_ID_EVENT_MARATHON_TOP);
        assert!(
            home_banners.iter().any(|b| b["banner_master_id"] == saved_custom.gacha_master_id
                && b["transition_id"] == SCENE_ID_GACHA_MENU),
            "expected custom Pick-Up banner in top-left Home carousel"
        );
        let appeal_logos: Vec<&str> = boot.body["fetch_bootstrap_pickup_info_response"]
            ["appeal_gachas"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["v"].as_str())
            .collect();
        assert_eq!(
            appeal_logos,
            vec!["'/&", "z7j", "Q%T"],
            "expected only compact transparent Scouting logos in appeal_gachas"
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn all_stars_pass_persistent_join_date_exchange_purchase_veteran_bonuses_and_scouting() {
        let Some((locale, rsa)) = load_test_env() else {
            return;
        };
        assert!(
            !locale.masterdata.subscription_continue_rewards.is_empty(),
            "expected official Veteran Bonus rewards loaded from m_subscription_continue_reward"
        );
        let db_path = std::env::temp_dir().join(format!(
            "idolfestive_all_stars_pass_test_{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&db_path);
        let store = UserDataStore::open(&db_path).unwrap();
        let backup_dir = std::env::temp_dir();

        // 1. FreeAuto mode: persistent join date, real Member ID = user_id, and +50 daily coins once per day.
        let free_cfg = RuntimeConfig::default();
        let (free_uid, _) = store
            .create_new_account(&locale, &free_cfg, None, "FREEAUTO1")
            .unwrap();
        let (m0, _) = store.load_user_model(free_uid).unwrap().unwrap();
        assert_eq!(m0.user_status.subscription_coin, 50_000);

        let _ = dispatch_rpc(
            "/bootstrap/fetchBootstrap",
            &store,
            &locale,
            &free_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(free_uid),
            1,
            r#"{"bootstrap_fetch_types":[1,2]}"#,
        )
        .unwrap();
        let (m1, _) = store.load_user_model(free_uid).unwrap().unwrap();
        let sub1 = m1
            .user_subscription_status_by_id
            .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
            .expect("FreeAuto must activate All Stars Pass");
        assert_eq!(sub1.subscription_pass_id, free_uid as i64);
        assert!(sub1.is_auto_renew);
        assert_eq!(sub1.continue_count, 1);
        assert_eq!(m1.user_status.subscription_coin, 50_050);
        let orig_free_start = sub1.start_date;

        // Second bootstrap on the same day keeps start_date unchanged and does not double-credit daily coins.
        let _ = dispatch_rpc(
            "/bootstrap/fetchBootstrap",
            &store,
            &locale,
            &free_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(free_uid),
            2,
            r#"{"bootstrap_fetch_types":[1,2]}"#,
        )
        .unwrap();
        let (m2, _) = store.load_user_model(free_uid).unwrap().unwrap();
        let sub2 = m2
            .user_subscription_status_by_id
            .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
            .unwrap();
        assert_eq!(sub2.start_date, orig_free_start);
        assert_eq!(m2.user_status.subscription_coin, 50_050);

        // Revoking a Pass even in FreeAuto mode removes 13001 from model, resets tier/dates, and stays revoked across bootstrap!
        let revoked_free = store.revoke_user_subscription(free_uid).unwrap();
        assert!(!revoked_free.active);
        assert_eq!(revoked_free.tier_name, "None");
        assert_eq!(revoked_free.continue_count, 0);
        assert_eq!(revoked_free.start_date, 0);
        assert_eq!(revoked_free.expire_date, 0);
        assert!(!revoked_free.has_membership_data());
        let boot_revoked = dispatch_rpc(
            "/bootstrap/fetchBootstrap",
            &store,
            &locale,
            &free_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(free_uid),
            3,
            r#"{"bootstrap_fetch_types":[1,2]}"#,
        )
        .unwrap();
        let diff_subs = boot_revoked.body["user_model_diff"]["user_subscription_status_by_id"]
            .as_array()
            .unwrap();
        assert_eq!(
            diff_subs,
            &vec![json!(idolfestive_userdata::ALL_STARS_PASS_MASTER_ID), Value::Null],
            "expected explicit [13001, null] diff so Unity clears revoked Pass immediately"
        );
        let (m3, _) = store.load_user_model(free_uid).unwrap().unwrap();
        assert!(
            m3.user_subscription_status_by_id.is_empty(),
            "FreeAuto must not silently revive an admin-revoked Pass"
        );

        // 2. InGameExchange mode: starts with 0 Member Coins, no free Pass, and hidden Pass Scouting.
        let mut econ_cfg = RuntimeConfig::default();
        econ_cfg.subscription_mode = SubscriptionMode::InGameExchange;
        econ_cfg.subscription_gold_price = 10_000_000;
        econ_cfg.subscription_coin_price = 500;

        let (uid, _) = store
            .create_new_account(&locale, &econ_cfg, None, "ECONPASS1")
            .unwrap();
        let (em0, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(em0.user_status.subscription_coin, 0);
        assert!(em0.user_subscription_status_by_id.is_empty());

        let _ = dispatch_rpc(
            "/bootstrap/fetchBootstrap",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            1,
            r#"{"bootstrap_fetch_types":[1,2]}"#,
        )
        .unwrap();
        let (em1, _) = store.load_user_model(uid).unwrap().unwrap();
        assert!(em1.user_subscription_status_by_id.is_empty());
        assert_eq!(em1.user_status.subscription_coin, 0);

        let gacha_before = dispatch_rpc(
            "/gacha/fetchGachaMenu",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            2,
            "{}",
        )
        .unwrap();
        assert!(
            !gacha_before.body["gacha_list"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["gacha_master_id"] == ALL_STARS_PASS_GACHA_ID),
            "All Stars Pass 7% UR Scouting must be hidden when Pass is inactive and no Ticket #9034 is held"
        );

        // Fetch Exchange Shop and verify both Gold (1200094) and Member Coin (40001001) offers exist.
        let trades = dispatch_rpc(
            "/trade/fetchTrade",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            3,
            "{}",
        )
        .unwrap();
        let trade_list = trades.body["trades"].as_array().unwrap();
        let gold_trade = trade_list
            .iter()
            .find(|t| t["trade_id"] == TRADE_ID_PASS_GOLD)
            .expect("Gold Exchange trade 1200");
        assert_eq!(
            gold_trade["products"][0]["product_id"],
            TRADE_PRODUCT_PASS_GOLD
        );
        assert_eq!(
            gold_trade["products"][0]["source_amount"],
            econ_cfg.subscription_gold_price
        );
        assert_eq!(
            gold_trade["products"][0]["contents"][0]["content_id"],
            ALL_STARS_PASS_TICKET_ID
        );

        let coin_trade = trade_list
            .iter()
            .find(|t| t["trade_id"] == TRADE_ID_PASS_MEMBER_COIN)
            .expect("Member Coin Renewal trade 40001");
        assert_eq!(
            coin_trade["products"][0]["product_id"],
            TRADE_PRODUCT_PASS_MEMBER_COIN
        );
        assert_eq!(
            coin_trade["products"][0]["source_amount"],
            econ_cfg.subscription_coin_price
        );

        // Attempting to buy with Member Coins while holding 0 coins refuses cleanly without granting Pass.
        let _ = dispatch_rpc(
            "/trade/executeTrade",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            4,
            &json!({ "product_id": TRADE_PRODUCT_PASS_MEMBER_COIN, "trade_count": 1 }).to_string(),
        )
        .unwrap();
        let (after_broke, _) = store.load_user_model(uid).unwrap().unwrap();
        assert!(after_broke.user_subscription_status_by_id.is_empty());

        // Purchase Month 1 via Gold Exchange (1200094).
        let gold_before = after_broke.user_status.game_money;
        let buy_gold = dispatch_rpc(
            "/trade/executeTrade",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            5,
            &json!({ "product_id": TRADE_PRODUCT_PASS_GOLD, "trade_count": 1 }).to_string(),
        )
        .unwrap();
        assert_eq!(buy_gold.body["is_send_present_box"], true);
        let (after_m1, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(
            after_m1.user_status.game_money,
            gold_before - econ_cfg.subscription_gold_price
        );
        let pass_m1 = after_m1
            .user_subscription_status_by_id
            .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
            .expect("Pass must be active after Gold Exchange purchase");
        assert_eq!(pass_m1.continue_count, 1);
        assert_eq!(pass_m1.subscription_pass_id, uid as i64);
        assert!(!pass_m1.is_auto_renew);
        let real_join_date = pass_m1.start_date;
        let m1_expire = pass_m1.expire_date;
        assert_eq!(
            after_m1
                .user_gacha_ticket_by_ticket_id
                .get(&ALL_STARS_PASS_TICKET_ID)
                .map(|t| t.normal_amount),
            Some(1)
        );
        // Official Month 1 Veteran Bonuses delivered to Present Box (includes Ticket 9024 + Star Gems + Title).
        let presents_m1 = store.list_presents(uid).unwrap();
        assert!(
            presents_m1.iter().any(|p| p.content_id == 9024),
            "expected Month 1 Veteran Bonus SR+ Ticket 9024 in Present Box"
        );

        let fetch_pass = dispatch_rpc(
            "/subscription/fetchSubscriptionPass",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            6,
            "{}",
        )
        .unwrap();
        assert_eq!(fetch_pass.body["before_continue_count"], 1);

        // Next bootstrap credits daily +50 Member Coins.
        let _ = dispatch_rpc(
            "/bootstrap/fetchBootstrap",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            7,
            r#"{"bootstrap_fetch_types":[1,2]}"#,
        )
        .unwrap();
        let (after_daily, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(after_daily.user_status.subscription_coin, 50);

        // All Stars Pass 7% UR Scouting is now visible, and pulling with Ticket #9034 consumes it.
        let gacha_after = dispatch_rpc(
            "/gacha/fetchGachaMenu",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            8,
            "{}",
        )
        .unwrap();
        assert!(
            gacha_after.body["gacha_list"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["gacha_master_id"] == ALL_STARS_PASS_GACHA_ID),
            "expected All Stars Pass 7% UR Scouting banner #940001 in /gacha/fetchGachaMenu"
        );

        let ticket_draw = dispatch_rpc(
            "/gacha/draw",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            9,
            &json!({
                "gacha_master_id": ALL_STARS_PASS_GACHA_ID,
                "gacha_draw_master_id": ALL_STARS_PASS_GACHA_ID * 10 + 1
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(ticket_draw.body["result_cards"].as_array().unwrap().len(), 1);
        let (mut after_draw, panels) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(
            after_draw
                .user_gacha_ticket_by_ticket_id
                .get(&ALL_STARS_PASS_TICKET_ID)
                .map(|t| t.normal_amount),
            Some(0),
            "Ticket #9034 must be consumed after ticket draw"
        );

        // Credit 500 Member Coins and renew Month 2 via Member Coin Exchange (40001001).
        after_draw.user_status.subscription_coin = 500;
        store.save_user_model(uid, &after_draw, &panels).unwrap();
        let _ = dispatch_rpc(
            "/trade/executeTrade",
            &store,
            &locale,
            &econ_cfg,
            &rsa,
            &backup_dir,
            None,
            Some(uid),
            10,
            &json!({ "product_id": TRADE_PRODUCT_PASS_MEMBER_COIN, "trade_count": 1 }).to_string(),
        )
        .unwrap();
        let (after_m2, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(after_m2.user_status.subscription_coin, 0);
        let pass_m2 = after_m2
            .user_subscription_status_by_id
            .get(&idolfestive_userdata::ALL_STARS_PASS_MASTER_ID)
            .unwrap();
        assert_eq!(pass_m2.continue_count, 2);
        assert_eq!(
            pass_m2.start_date, real_join_date,
            "renewing must preserve original join date"
        );
        assert_eq!(
            pass_m2.expire_date,
            m1_expire + idolfestive_userdata::ALL_STARS_PASS_MONTH_SECS
        );
        let presents_m2 = store.list_presents(uid).unwrap();
        assert!(
            presents_m2.iter().any(|p| p.content_id == 9003),
            "expected Month 2 Veteran Bonus UR Ticket 9003 in Present Box"
        );

        // Admin month tweaking supports arbitrary activated month counts and cleanly resets on revoke or 0 months.
        let gold = store.set_user_subscription_months(uid, 6, false).unwrap();
        assert!(gold.active);
        assert_eq!(gold.tier_name, "Gold");
        assert_eq!(gold.continue_count, 6);
        assert_eq!(gold.start_date, real_join_date);

        let rainbow = store.set_user_subscription_months(uid, 30, false).unwrap();
        assert_eq!(rainbow.tier_name, "Rainbow");
        assert_eq!(rainbow.continue_count, 30);
        assert_eq!(rainbow.start_date, real_join_date);

        let revoked = store.revoke_user_subscription(uid).unwrap();
        assert!(!revoked.active);
        assert_eq!(revoked.tier_name, "None");
        assert_eq!(revoked.continue_count, 0);
        assert_eq!(revoked.start_date, 0);
        assert_eq!(revoked.expire_date, 0);
        assert!(!revoked.has_membership_data());

        // Re-activating after full revoke starts fresh at Month 1 (Bronze).
        let restarted = store
            .grant_or_extend_subscription(&locale, uid, 1, false, false)
            .unwrap();
        assert!(restarted.active);
        assert_eq!(restarted.tier_name, "Bronze");
        assert_eq!(restarted.continue_count, 1);

        // Tweaking months to 0 delegates cleanly to full revoke & reset.
        let zeroed = store.set_user_subscription_months(uid, 0, false).unwrap();
        assert!(!zeroed.active);
        assert_eq!(zeroed.tier_name, "None");
        assert_eq!(zeroed.continue_count, 0);
        assert_eq!(zeroed.start_date, 0);
        assert_eq!(zeroed.expire_date, 0);

        let _ = std::fs::remove_file(&db_path);
    }
}
