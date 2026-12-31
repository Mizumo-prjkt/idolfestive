use anyhow::{Context, Result};
use chrono::{FixedOffset, TimeZone};
use idolfestive_core::PhaseTimer;
use idolfestive_core::enums::*;
use idolfestive_core::resolver::ResolvedPaths;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use tracing::info;

use crate::events::EventCatalog;
use crate::masterdata::{ContentRow, SharedMasterdata};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GachaGroupData {
    pub group_master_id: i32,
    pub group_weight: i64,
    pub card_ids: Vec<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GachaGuaranteeData {
    pub gacha_guarantee_master_id: i32,
    pub handler: String,
    pub card_set_sql: String,
    pub guaranteed_cards: HashSet<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerGachaEntry {
    pub gacha_master_id: i32,
    pub client_gacha: Value,
    pub gacha_groups: Vec<i32>,
    pub draw_guarantees: Vec<Vec<i32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginBonusData {
    pub login_bonus_id: i32,
    pub login_bonus_type: i32,
    pub start_at: i64,
    pub end_at: i64,
    pub background_id: i32,
    pub whiteboard_texture_asset: Option<String>,
    pub handler: String,
    pub handler_config: String,
    pub day_rewards: HashMap<i32, Vec<ContentRow>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerTradeEntry {
    pub trade_id: i32,
    pub raw_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerTradeProduct {
    pub product_id: i32,
    pub trade_id: i32,
    pub source_amount: i32,
    pub contents: Vec<ContentRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyTheaterData {
    pub lang: String,
    pub daily_theater_id: i32,
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub title: String,
    pub detail_text: String,
    pub published_at: i64,
    pub members: Vec<i32>,
}

#[derive(Default)]
pub struct ServerData {
    pub gachas: HashMap<i32, ServerGachaEntry>,
    pub gacha_list: Vec<ServerGachaEntry>,
    pub gacha_groups: HashMap<i32, GachaGroupData>,
    pub gacha_guarantees: HashMap<i32, GachaGuaranteeData>,
    pub trades: HashMap<i32, ServerTradeEntry>,
    pub trade_products: HashMap<i32, ServerTradeProduct>,
    pub ng_words: HashSet<String>,
    pub login_bonuses: HashMap<i32, LoginBonusData>,
    pub server_dictionaries: HashMap<String, HashMap<String, String>>,
    pub daily_theaters: HashMap<String, HashMap<i32, DailyTheaterData>>,
    pub latest_daily_theater_id: HashMap<String, i32>,
    pub events: EventCatalog,
}

impl ServerData {
    pub fn init_and_load(
        paths: &ResolvedPaths,
        master: &SharedMasterdata,
        rebuild: bool,
    ) -> Result<Self> {
        let timer = PhaseTimer::start("serverdata_init_load");
        let db_path = &paths.serverdata_db;
        if rebuild && db_path.exists() {
            fs::remove_file(db_path)?;
        }

        let mut conn = Connection::open(db_path)
            .with_context(|| format!("failed to open serverdata DB {}", db_path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS s_gacha_group (
                 group_master_id INTEGER PRIMARY KEY,
                 group_weight INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS s_gacha_card (
                 group_master_id INTEGER NOT NULL,
                 card_master_id INTEGER NOT NULL,
                 PRIMARY KEY (group_master_id, card_master_id)
             );
             CREATE TABLE IF NOT EXISTS s_gacha_guarantee (
                 gacha_guarantee_master_id INTEGER PRIMARY KEY,
                 handler TEXT NOT NULL,
                 card_set_sql TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS s_gacha (
                 gacha_master_id INTEGER PRIMARY KEY,
                 client_gacha TEXT NOT NULL,
                 gacha_groups TEXT NOT NULL,
                 draw_guarantees TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS s_trade (
                 trade_id INTEGER PRIMARY KEY,
                 raw_json TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS s_trade_product (
                 product_id INTEGER PRIMARY KEY,
                 trade_id INTEGER NOT NULL,
                 source_amount INTEGER NOT NULL,
                 contents_json TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS s_ng_word (
                 word TEXT PRIMARY KEY
             );
             CREATE TABLE IF NOT EXISTS s_login_bonus (
                 login_bonus_id INTEGER PRIMARY KEY,
                 login_bonus_type INTEGER NOT NULL,
                 start_at INTEGER NOT NULL,
                 end_at INTEGER NOT NULL,
                 background_id INTEGER NOT NULL,
                 whiteboard_texture_asset TEXT,
                 handler TEXT NOT NULL,
                 handler_config TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS s_login_bonus_reward_content (
                 login_bonus_id INTEGER NOT NULL,
                 day INTEGER NOT NULL,
                 content_type INTEGER NOT NULL,
                 content_id INTEGER NOT NULL,
                 content_amount INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS s_dictionary (
                 lang TEXT NOT NULL,
                 id TEXT NOT NULL,
                 message TEXT NOT NULL,
                 PRIMARY KEY (lang, id)
             );
             CREATE TABLE IF NOT EXISTS s_daily_theater (
                 lang TEXT NOT NULL,
                 daily_theater_id INTEGER NOT NULL,
                 year INTEGER NOT NULL,
                 month INTEGER NOT NULL,
                 day INTEGER NOT NULL,
                 title TEXT NOT NULL,
                 detail_text TEXT NOT NULL,
                 published_at INTEGER NOT NULL,
                 PRIMARY KEY (lang, daily_theater_id)
             );
             CREATE TABLE IF NOT EXISTS s_daily_theater_member (
                 lang TEXT NOT NULL,
                 daily_theater_id INTEGER NOT NULL,
                 member_master_id INTEGER NOT NULL,
                 PRIMARY KEY (lang, daily_theater_id, member_master_id)
             );",
        )?;

        let init_dir = paths
            .server_init_jsons_dir
            .as_ref()
            .map(|r| r.canonical_path.as_path());
        seed_gacha_if_empty(&mut conn, master, init_dir)?;
        seed_trade_if_empty(&mut conn, init_dir)?;
        seed_ng_words_if_empty(&mut conn, init_dir)?;
        seed_login_bonus_if_empty(&mut conn)?;
        repair_legacy_login_bonus_content_ids(&mut conn)?;
        seed_server_dictionary_if_present(&mut conn, &paths.assets_db_root.canonical_path)?;
        seed_daily_theater_if_empty(&mut conn, paths)?;

        let events = EventCatalog::load(paths);
        let data = load_all_from_db(&conn, master, events)?;
        let dt_total: usize = data.daily_theaters.values().map(HashMap::len).sum();
        timer.finish(format!(
            "gachas={} gacha_groups={} trades={} trade_products={} ng_words={} login_bonuses={} daily_theaters={} events={}",
            data.gachas.len(),
            data.gacha_groups.len(),
            data.trades.len(),
            data.trade_products.len(),
            data.ng_words.len(),
            data.login_bonuses.len(),
            dt_total,
            data.events.total_count()
        ));
        Ok(data)
    }

    pub fn contains_ng_word(&self, input: &str) -> bool {
        let lower = input.to_lowercase();
        self.ng_words
            .iter()
            .any(|w| !w.is_empty() && lower.contains(w.as_str()))
    }
}

fn table_is_empty(conn: &Connection, table: &str) -> Result<bool> {
    let cnt: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {}", table), [], |r| r.get(0))?;
    Ok(cnt == 0)
}

fn build_clean_room_gacha_appeals(master: &SharedMasterdata, school_filter: Option<i32>) -> Vec<Value> {
    let mut ur_cards: Vec<(i32, &str)> = master
        .cards
        .values()
        .filter(|c| {
            c.card_rarity_type == CARD_RARITY_TYPE_U_RARE
                && school_filter.is_none_or(|school| (c.member_m_id / 100) == school)
        })
        .map(|c| (c.id, c.image_asset_path(true)))
        .filter(|(_, img)| !img.is_empty())
        .collect();
    ur_cards.sort_by(|a, b| b.0.cmp(&a.0));

    ur_cards
        .into_iter()
        .take(3)
        .map(|(card_id, img)| {
            json!({
                "card_master_id": card_id,
                "appearance_type": 1,
                "main_image_asset": { "v": img },
                "sub_image_asset": { "v": null },
                "text_image_asset": { "v": null }
            })
        })
        .collect()
}

fn clean_room_draw_entry(
    draw_count: i32,
    payment_type: i32,
    payment_master_id: i32,
    payment_amount: i32,
    description: Option<&str>,
    guarantees: Vec<i32>,
) -> Value {
    json!({
        "recover_type": 1,
        "recover_at": null,
        "draw_count": draw_count,
        "gacha_payment_type": payment_type,
        "gacha_payment_master_id": payment_master_id,
        "gacha_payment_amount": payment_amount,
        "gacha_point_amount": null,
        "description": description.map(|d| json!({ "dot_under_text": d })),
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
        "is_subscription": false,
        "guarantees": guarantees
    })
}

/// Synthesizes clean-room permanent scouting banners directly from loaded masterdata
/// when no external `server init jsons/gacha.json` override is configured.
pub fn build_clean_room_gachas(master: &SharedMasterdata) -> Vec<Value> {
    const ALL_GROUPS: [i32; 9] = [100, 200, 300, 101, 201, 301, 102, 202, 302];
    const PERMANENT_END_AT: i64 = 1_924_927_200; // 2030-12-31

    let mut entries = Vec::new();
    let all_appeals = build_clean_room_gacha_appeals(master, None);

    // Tutorial Scouting (required during TUTORIAL_PHASE_GACHA, gacha_master_id = 999999).
    entries.push(json!({
        "gacha_master_id": 999_999,
        "gacha_groups": ALL_GROUPS,
        "gacha_type": 3,
        "gacha_draw_type": 1,
        "title": { "dot_under_text": "Tutorial Scouting" },
        "banner_image_asset": { "v": null },
        "is_time_limited": true,
        "end_at": PERMANENT_END_AT,
        "point_master_id": null,
        "point_exchange_expire_at": null,
        "appeal_at": PERMANENT_END_AT,
        "notice_id": 1000,
        "appeal_view": 1,
        "gacha_appeals": all_appeals,
        "gacha_draws": [
            clean_room_draw_entry(1, 1, 0, 0, Some("Free Tutorial Scout (1 UR Guaranteed)"), vec![1])
        ],
        "gacha_draw_stepup": null
    }));

    // All-Stars Permanent Scouting (Star Gems + Scouting Tickets).
    entries.push(json!({
        "gacha_master_id": 100_001,
        "gacha_groups": ALL_GROUPS,
        "gacha_type": 1,
        "gacha_draw_type": 1,
        "title": { "dot_under_text": "All-Stars Scouting" },
        "banner_image_asset": { "v": null },
        "is_time_limited": false,
        "end_at": PERMANENT_END_AT,
        "point_master_id": null,
        "point_exchange_expire_at": null,
        "appeal_at": PERMANENT_END_AT,
        "notice_id": 1000,
        "appeal_view": 1,
        "gacha_appeals": all_appeals,
        "gacha_draws": [
            clean_room_draw_entry(1, 1, 0, 50, None, vec![]),
            clean_room_draw_entry(10, 1, 0, 500, Some("1 SR+ Guaranteed"), vec![2]),
            clean_room_draw_entry(1, 2, 9001, 1, Some("Scouting Ticket"), vec![]),
            clean_room_draw_entry(1, 2, 9002, 1, Some("SR+ Scouting Ticket"), vec![2]),
            clean_room_draw_entry(1, 2, 9015, 1, Some("UR Scouting Ticket"), vec![1])
        ],
        "gacha_draw_stepup": null
    }));

    // Per-school permanent scouting banners (only added when cards exist for that school).
    let school_specs: [(i32, i32, &str, [i32; 3]); 3] = [
        (100_002, 0, "u's Scouting", [100, 200, 300]),
        (100_003, 1, "Aqours Scouting", [101, 201, 301]),
        (100_004, 2, "Nijigasaki Scouting", [102, 202, 302]),
    ];
    for (gacha_id, school, title, groups) in school_specs {
        let has_cards = master
            .cards
            .values()
            .any(|c| (c.member_m_id / 100) == school);
        if !has_cards && !master.cards.is_empty() {
            continue;
        }
        let school_appeals = build_clean_room_gacha_appeals(master, Some(school));
        entries.push(json!({
            "gacha_master_id": gacha_id,
            "gacha_groups": groups,
            "gacha_type": 1,
            "gacha_draw_type": 1,
            "title": { "dot_under_text": title },
            "banner_image_asset": { "v": null },
            "is_time_limited": false,
            "end_at": PERMANENT_END_AT,
            "point_master_id": null,
            "point_exchange_expire_at": null,
            "appeal_at": PERMANENT_END_AT,
            "notice_id": 1000,
            "appeal_view": 1,
            "gacha_appeals": if school_appeals.is_empty() { all_appeals.clone() } else { school_appeals },
            "gacha_draws": [
                clean_room_draw_entry(1, 1, 0, 50, None, vec![]),
                clean_room_draw_entry(10, 1, 0, 500, Some("1 SR+ Guaranteed"), vec![2])
            ],
            "gacha_draw_stepup": null
        }));
    }

    // Guaranteed UR 10-Pull Scouting.
    entries.push(json!({
        "gacha_master_id": 100_005,
        "gacha_groups": ALL_GROUPS,
        "gacha_type": 1,
        "gacha_draw_type": 1,
        "title": { "dot_under_text": "UR Guaranteed Scouting" },
        "banner_image_asset": { "v": null },
        "is_time_limited": false,
        "end_at": PERMANENT_END_AT,
        "point_master_id": null,
        "point_exchange_expire_at": null,
        "appeal_at": PERMANENT_END_AT,
        "notice_id": 1000,
        "appeal_view": 1,
        "gacha_appeals": all_appeals,
        "gacha_draws": [
            clean_room_draw_entry(10, 1, 0, 500, Some("1 UR Guaranteed"), vec![1])
        ],
        "gacha_draw_stepup": null
    }));

    entries
}

fn clean_room_trade_product(
    product_id: i32,
    source_amount: i32,
    content_type: i32,
    content_id: i32,
    content_amount: i32,
) -> Value {
    json!({
        "product_id": product_id,
        "source_amount": source_amount,
        "stock_amount": null,
        "traded_count": 0,
        "contents": [{
            "content_type": content_type,
            "content_id": content_id,
            "content_amount": content_amount
        }]
    })
}

/// Synthesizes clean-room Exchange Shop entries directly from official enum/masterdata IDs
/// when no external `server init jsons/trade.json` override is configured.
pub fn build_clean_room_trades() -> Vec<Value> {
    const START_AT: i64 = 1_569_456_000;

    vec![
        // Gold Exchange (trade_id = 1200; also hosts the injected All Stars Pass Gold offer).
        json!({
            "trade_id": 1200,
            "banner_image_path": { "v": null },
            "source_content_type": CONTENT_TYPE_GAME_MONEY,
            "source_content_id": 1200,
            "source_thumbnail_asset_path": { "v": null },
            "start_at": START_AT,
            "end_at": null,
            "reset_at": null,
            "monthly_reset": false,
            "products": [
                clean_room_trade_product(1_200_001, 50_000, CONTENT_TYPE_RECOVERY_LP, 1300, 1),
                clean_room_trade_product(1_200_002, 100_000, CONTENT_TYPE_RECOVERY_LP, 1301, 1),
                clean_room_trade_product(1_200_003, 50_000, CONTENT_TYPE_RECOVERY_AP, 2200, 1),
                clean_room_trade_product(1_200_004, 100_000, CONTENT_TYPE_CARD_EXP, 1100, 100_000),
                clean_room_trade_product(1_200_005, 100_000, CONTENT_TYPE_STORY_EVENT_UNLOCK, 17001, 3),
                clean_room_trade_product(1_200_006, 200_000, CONTENT_TYPE_TRAINING_MATERIAL, 1900, 20),
                clean_room_trade_product(1_200_007, 200_000, CONTENT_TYPE_TRAINING_MATERIAL, 1901, 10),
                clean_room_trade_product(1_200_008, 250_000, CONTENT_TYPE_TRAINING_MATERIAL, 1902, 5),
                clean_room_trade_product(1_200_009, 250_000, CONTENT_TYPE_TRAINING_MATERIAL, 1700, 5),
                clean_room_trade_product(1_200_010, 500_000, CONTENT_TYPE_GRADE_UPPER, 1800, 25),
                clean_room_trade_product(1_200_011, 500_000, CONTENT_TYPE_GACHA_TICKET, 9001, 1),
                clean_room_trade_product(1_200_012, 1_000_000, CONTENT_TYPE_GACHA_TICKET, 9002, 1),
                clean_room_trade_product(1_200_013, 2_500_000, CONTENT_TYPE_GACHA_TICKET, 9015, 1)
            ]
        }),
        // School Idol Radiance Exchange (trade_id = 1800).
        json!({
            "trade_id": 1800,
            "banner_image_path": { "v": null },
            "source_content_type": CONTENT_TYPE_GRADE_UPPER,
            "source_content_id": 1800,
            "source_thumbnail_asset_path": { "v": null },
            "start_at": START_AT,
            "end_at": null,
            "reset_at": null,
            "monthly_reset": false,
            "products": [
                clean_room_trade_product(1_800_001, 5, CONTENT_TYPE_RECOVERY_LP, 1301, 1),
                clean_room_trade_product(1_800_002, 10, CONTENT_TYPE_SNS_COIN, 0, 50),
                clean_room_trade_product(1_800_003, 15, CONTENT_TYPE_GACHA_TICKET, 9001, 1),
                clean_room_trade_product(1_800_004, 50, CONTENT_TYPE_GACHA_TICKET, 9002, 1),
                clean_room_trade_product(1_800_005, 125, CONTENT_TYPE_GACHA_TICKET, 9015, 1)
            ]
        }),
    ]
}

fn seed_gacha_if_empty(
    conn: &mut Connection,
    master: &SharedMasterdata,
    init_dir: Option<&Path>,
) -> Result<()> {
    if !table_is_empty(conn, "s_gacha")? {
        return Ok(());
    }
    let tx = conn.transaction()?;

    let weights = [(10, 85i64), (20, 10i64), (30, 5i64)];
    for (rarity, weight) in weights {
        for school in 0..3 {
            let group_id = rarity * 10 + school;
            tx.execute(
                "INSERT OR IGNORE INTO s_gacha_group (group_master_id, group_weight) VALUES (?1, ?2)",
                params![group_id, weight],
            )?;
            for card in master.cards.values() {
                if card.card_rarity_type == rarity && (card.member_m_id / 100) == school {
                    tx.execute(
                        "INSERT OR IGNORE INTO s_gacha_card (group_master_id, card_master_id) VALUES (?1, ?2)",
                        params![group_id, card.id],
                    )?;
                }
            }
        }
    }

    let guarantees = [
        (0, "guaranteed_new_card", ""),
        (1, "guaranteed_card_set", "card_rarity_type = 30"),
        (2, "guaranteed_card_set", "card_rarity_type >= 20"),
        (3, "guaranteed_card_set", "passive_skill_slot == 2"),
    ];
    for (id, handler, sql) in guarantees {
        tx.execute(
            "INSERT OR IGNORE INTO s_gacha_guarantee (gacha_guarantee_master_id, handler, card_set_sql) VALUES (?1, ?2, ?3)",
            params![id, handler, sql],
        )?;
    }

    let gacha_json_path = init_dir.map(|d| d.join("gacha.json")).filter(|p| p.exists());
    let (mut entries, source_label): (Vec<Value>, String) = if let Some(ref p) = gacha_json_path {
        let raw = fs::read_to_string(p)
            .with_context(|| format!("failed to read {}", p.display()))?;
        let parsed: Vec<Value> = serde_json::from_str(&raw)
            .with_context(|| format!("invalid JSON in {}", p.display()))?;
        (parsed, format!("custom override {}", p.display()))
    } else {
        (
            build_clean_room_gachas(master),
            "built-in clean-room defaults".to_string(),
        )
    };

    for entry in &mut entries {
        let gacha_id = entry
            .get("gacha_master_id")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        let groups: Vec<i32> = entry
            .get("gacha_groups")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_i64().map(|n| n as i32))
                    .collect()
            })
            .unwrap_or_default();

        let mut draw_guarantees: Vec<Vec<i32>> = Vec::new();
        if let Some(draws) = entry.get_mut("gacha_draws").and_then(Value::as_array_mut) {
            for (i, draw) in draws.iter_mut().enumerate() {
                if let Some(obj) = draw.as_object_mut() {
                    obj.insert(
                        "gacha_draw_master_id".into(),
                        Value::from(gacha_id * 10 + i as i32),
                    );
                    let g_vec: Vec<i32> = obj
                        .remove("guarantees")
                        .and_then(|v| v.as_array().cloned())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_i64().map(|n| n as i32))
                                .collect()
                        })
                        .unwrap_or_default();
                    draw_guarantees.push(g_vec);
                }
            }
        }

        if let Some(obj) = entry.as_object_mut() {
            obj.remove("gacha_groups");
        }

        tx.execute(
            "INSERT OR REPLACE INTO s_gacha (gacha_master_id, client_gacha, gacha_groups, draw_guarantees) \
             VALUES (?1, ?2, ?3, ?4)",
            params![
                gacha_id,
                serde_json::to_string(entry)?,
                serde_json::to_string(&groups)?,
                serde_json::to_string(&draw_guarantees)?
            ],
        )?;
    }
    info!(count = entries.len(), source = %source_label, "Seeded s_gacha");

    tx.commit()?;
    Ok(())
}

fn seed_trade_if_empty(conn: &mut Connection, init_dir: Option<&Path>) -> Result<()> {
    if !table_is_empty(conn, "s_trade")? {
        return Ok(());
    }
    let trade_json_path = init_dir.map(|d| d.join("trade.json")).filter(|p| p.exists());
    let (mut trades, source_label): (Vec<Value>, String) = if let Some(ref p) = trade_json_path {
        let raw = fs::read_to_string(p)
            .with_context(|| format!("failed to read {}", p.display()))?;
        let parsed: Vec<Value> = serde_json::from_str(&raw)
            .with_context(|| format!("invalid JSON in {}", p.display()))?;
        (parsed, format!("custom override {}", p.display()))
    } else {
        (
            build_clean_room_trades(),
            "built-in clean-room defaults".to_string(),
        )
    };

    let tx = conn.transaction()?;
    let mut prod_count = 0usize;
    for trade in &mut trades {
        let trade_id = trade.get("trade_id").and_then(Value::as_i64).unwrap_or(0) as i32;
        if let Some(obj) = trade.as_object_mut() {
            obj.insert("end_at".into(), Value::Null);
            obj.insert("reset_at".into(), Value::Null);
            if let Some(products) = obj.get_mut("products").and_then(Value::as_array_mut) {
                for p in products.iter_mut() {
                    if let Some(po) = p.as_object_mut() {
                        po.insert("trade_id".into(), Value::from(trade_id));
                        po.insert("stock_amount".into(), Value::Null);
                        let product_id =
                            po.get("product_id").and_then(Value::as_i64).unwrap_or(0) as i32;
                        let source_amount =
                            po.get("source_amount").and_then(Value::as_i64).unwrap_or(0) as i32;
                        let contents_json = po
                            .get("contents")
                            .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into()))
                            .unwrap_or_else(|| "[]".into());
                        tx.execute(
                            "INSERT OR REPLACE INTO s_trade_product (product_id, trade_id, source_amount, contents_json) \
                             VALUES (?1, ?2, ?3, ?4)",
                            params![product_id, trade_id, source_amount, contents_json],
                        )?;
                        prod_count += 1;
                    }
                }
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO s_trade (trade_id, raw_json) VALUES (?1, ?2)",
            params![trade_id, serde_json::to_string(trade)?],
        )?;
    }
    tx.commit()?;
    info!(trades = trades.len(), products = prod_count, source = %source_label, "Seeded s_trade");
    Ok(())
}

fn seed_ng_words_if_empty(conn: &mut Connection, init_dir: Option<&Path>) -> Result<()> {
    let Some(init_dir) = init_dir else {
        return Ok(());
    };
    if !table_is_empty(conn, "s_ng_word")? {
        return Ok(());
    }
    let tx = conn.transaction()?;
    let mut total = 0usize;
    for name in ["wordlist_gl.json", "wordlist_jp.json"] {
        let p = init_dir.join(name);
        if !p.exists() {
            continue;
        }
        let raw = fs::read_to_string(&p)?;
        let words: Vec<String> = serde_json::from_str(&raw)?;
        for w in words {
            tx.execute(
                "INSERT OR IGNORE INTO s_ng_word (word) VALUES (?1)",
                params![w.to_lowercase()],
            )?;
            total += 1;
        }
    }
    tx.commit()?;
    if total > 0 {
        info!(words = total, "Seeded s_ng_word from custom wordlists");
    }
    Ok(())
}

fn seed_login_bonus_if_empty(conn: &mut Connection) -> Result<()> {
    if !table_is_empty(conn, "s_login_bonus")? {
        return Ok(());
    }
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO s_login_bonus VALUES (1000001, ?1, 0, 2147483647, 100100700, ':7S', 'beginner_login_bonus', '')",
        params![LOGIN_BONUS_TYPE_NORMAL],
    )?;
    tx.execute(
        "INSERT INTO s_login_bonus VALUES (1000002, ?1, 0, 2147483647, 100100700, '/4n', 'normal_login_bonus', '')",
        params![LOGIN_BONUS_TYPE_NORMAL],
    )?;
    tx.execute(
        "INSERT INTO s_login_bonus VALUES (1000003, ?1, 0, 2147483647, 0, NULL, 'birthday_login_bonus', 'random')",
        params![LOGIN_BONUS_TYPE_BIRTHDAY],
    )?;

    // Official SIFAS masterdata content IDs:
    // Gold=1200, SRScoutingTicket=9002, EXP=1100, ShowCandy100=1301, StarGem=0,
    // MemoryKey=17001, URScoutingTicket=9015, ShowCandy50=1300, TrainingTicket=2200.
    let rewards = [
        (1000001, 1, CONTENT_TYPE_GAME_MONEY, 1200, 300_000),
        (1000001, 2, CONTENT_TYPE_GACHA_TICKET, 9002, 1),
        (1000001, 3, CONTENT_TYPE_CARD_EXP, 1100, 300_000),
        (1000001, 4, CONTENT_TYPE_RECOVERY_LP, 1301, 1),
        (1000001, 5, CONTENT_TYPE_SNS_COIN, 0, 50),
        (1000001, 6, CONTENT_TYPE_STORY_EVENT_UNLOCK, 17001, 7),
        (1000001, 7, CONTENT_TYPE_GACHA_TICKET, 9015, 1),
        (1000002, 1, CONTENT_TYPE_RECOVERY_LP, 1300, 1),
        (1000002, 2, CONTENT_TYPE_SNS_COIN, 0, 10),
        (1000002, 3, CONTENT_TYPE_RECOVERY_AP, 2200, 1),
        (1000002, 4, CONTENT_TYPE_SNS_COIN, 0, 20),
        (1000002, 5, CONTENT_TYPE_RECOVERY_LP, 1300, 1),
        (1000002, 6, CONTENT_TYPE_STORY_EVENT_UNLOCK, 17001, 1),
        (1000002, 7, CONTENT_TYPE_SNS_COIN, 0, 30),
    ];
    for (bid, day, ct, cid, amt) in rewards {
        tx.execute(
            "INSERT INTO s_login_bonus_reward_content VALUES (?1, ?2, ?3, ?4, ?5)",
            params![bid, day, ct, cid, amt],
        )?;
    }

    tx.commit()?;
    Ok(())
}

/// Repairs pre-existing `serverdata.db` files that were seeded with legacy non-masterdata
/// login bonus item IDs (which cause Unity KeyNotFoundException / white-screen hangs).
fn repair_legacy_login_bonus_content_ids(conn: &mut Connection) -> Result<()> {
    let remaps = [
        (CONTENT_TYPE_GACHA_TICKET, 17005, 9002),
        (CONTENT_TYPE_GACHA_TICKET, 17006, 9015),
        (CONTENT_TYPE_CARD_EXP, 1300, 1100),
        (CONTENT_TYPE_RECOVERY_LP, 101, 1300),
        (CONTENT_TYPE_RECOVERY_LP, 102, 1301),
        (CONTENT_TYPE_SNS_COIN, 1001, 0),
        (CONTENT_TYPE_STORY_EVENT_UNLOCK, 21000, 17001),
    ];
    let tx = conn.transaction()?;
    for (ct, old_id, new_id) in remaps {
        tx.execute(
            "UPDATE s_login_bonus_reward_content SET content_id = ?1 \
             WHERE content_type = ?2 AND content_id = ?3",
            params![new_id, ct, old_id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn seed_server_dictionary_if_present(conn: &mut Connection, assets_db_root: &Path) -> Result<()> {
    if !table_is_empty(conn, "s_dictionary")? {
        return Ok(());
    }
    let Some(assets_root) = assets_db_root.parent() else {
        return Ok(());
    };
    let dict_json = assets_root.join("dictionary.json");
    if !dict_json.exists() {
        return Ok(());
    }
    let raw = fs::read_to_string(&dict_json)?;
    let parsed: HashMap<String, HashMap<String, String>> = serde_json::from_str(&raw)?;
    let tx = conn.transaction()?;
    for (id, langs) in parsed {
        for (lang, msg) in langs {
            tx.execute(
                "INSERT OR REPLACE INTO s_dictionary (lang, id, message) VALUES (?1, ?2, ?3)",
                params![lang, id, msg],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

#[derive(Deserialize)]
struct RawDailyTheaterJson {
    language: String,
    daily_theater_id: i32,
    year: i32,
    month: i32,
    day: i32,
    title: String,
    detail_text: String,
}

fn extract_daily_theater_members(detail_text: &str) -> Vec<i32> {
    let mut members: Vec<i32> = Vec::new();
    let mut rest = detail_text;
    while let Some(pos) = rest.find("<:th_ch0") {
        let after = &rest[pos + 8..];
        if after.len() >= 5 && after.as_bytes()[3] == b'/' && after.as_bytes()[4] == b'>' {
            if let Ok(mid) = after[..3].parse::<i32>()
                && mid > 0
                && !members.contains(&mid)
            {
                members.push(mid);
            }
            rest = &after[5..];
        } else {
            rest = &rest[pos + 8..];
        }
    }
    members.sort_unstable();
    members
}

fn jst_midnight_unix(year: i32, month: i32, day: i32) -> i64 {
    let jst = FixedOffset::east_opt(9 * 3600).expect("valid JST offset");
    jst.with_ymd_and_hms(year, month.max(1) as u32, day.max(1) as u32, 0, 0, 0)
        .single()
        .map(|dt| dt.timestamp())
        .unwrap_or(0)
}

fn collect_json_files_recursive(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_json_files_recursive(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("json") {
            out.push(path);
        }
    }
}

fn seed_daily_theater_if_empty(conn: &mut Connection, paths: &ResolvedPaths) -> Result<()> {
    if !table_is_empty(conn, "s_daily_theater")? {
        return Ok(());
    }

    let assets_db = &paths.assets_db_root.canonical_path;
    let mut candidates: Vec<std::path::PathBuf> = vec![
        paths.workspace_root.join("assets").join("daily_theater"),
    ];
    if let Some(assets_root) = assets_db.parent() {
        candidates.push(assets_root.join("daily_theater"));
    }

    let mut json_files: Vec<std::path::PathBuf> = Vec::new();
    let mut chosen_dir: Option<std::path::PathBuf> = None;
    for dir in candidates {
        if dir.is_dir() {
            collect_json_files_recursive(&dir, &mut json_files);
            if !json_files.is_empty() {
                chosen_dir = Some(dir);
                break;
            }
        }
    }

    let tx = conn.transaction()?;
    let mut inserted = 0usize;
    if !json_files.is_empty() {
        let mut dt_stmt = tx.prepare(
            "INSERT OR IGNORE INTO s_daily_theater \
             (lang, daily_theater_id, year, month, day, title, detail_text, published_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        let mut mem_stmt = tx.prepare(
            "INSERT OR IGNORE INTO s_daily_theater_member \
             (lang, daily_theater_id, member_master_id) VALUES (?1, ?2, ?3)",
        )?;
        for path in &json_files {
            let Ok(raw) = fs::read_to_string(path) else {
                continue;
            };
            let Ok(item) = serde_json::from_str::<RawDailyTheaterJson>(&raw) else {
                continue;
            };
            let published_at = jst_midnight_unix(item.year, item.month, item.day);
            let members = extract_daily_theater_members(&item.detail_text);
            dt_stmt.execute(params![
                item.language,
                item.daily_theater_id,
                item.year,
                item.month,
                item.day,
                item.title,
                item.detail_text,
                published_at
            ])?;
            for mid in members {
                mem_stmt.execute(params![item.language, item.daily_theater_id, mid])?;
            }
            inserted += 1;
        }
    } else {
        // Fallback welcome skit so Daily Theater works cleanly even without external skit archives.
        let detail = "<:th_ch0002/>Welcome to the IdolFestive Private Server Daily Theater!<:dt_line_end/><:th_ch0001/>Drop official Daily Theater JSON files into assets/daily_theater to unlock the full archive!<:dt_line_end/>";
        let published_at = jst_midnight_unix(2023, 6, 30);
        tx.execute(
            "INSERT OR IGNORE INTO s_daily_theater \
             (lang, daily_theater_id, year, month, day, title, detail_text, published_at) \
             VALUES ('en', 1009999, 2023, 6, 30, 'Welcome to Daily Theater!', ?1, ?2)",
            params![detail, published_at],
        )?;
        for mid in [1i32, 2] {
            tx.execute(
                "INSERT OR IGNORE INTO s_daily_theater_member VALUES ('en', 1009999, ?1)",
                params![mid],
            )?;
        }
        inserted = 1;
    }
    tx.commit()?;
    if let Some(dir) = chosen_dir {
        info!(count = inserted, path = %dir.display(), "Seeded s_daily_theater from JSON skits");
    } else {
        info!(count = inserted, "Seeded fallback s_daily_theater skit");
    }
    Ok(())
}

fn load_all_from_db(
    conn: &Connection,
    master: &SharedMasterdata,
    events: EventCatalog,
) -> Result<ServerData> {
    let mut gacha_groups: HashMap<i32, GachaGroupData> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT group_master_id, group_weight FROM s_gacha_group")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i64>(1)?)))? {
            let (id, w) = row?;
            gacha_groups.insert(
                id,
                GachaGroupData {
                    group_master_id: id,
                    group_weight: w,
                    card_ids: Vec::new(),
                },
            );
        }
    }
    {
        let mut stmt = conn.prepare("SELECT group_master_id, card_master_id FROM s_gacha_card")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
            let (gid, cid) = row?;
            if let Some(g) = gacha_groups.get_mut(&gid) {
                g.card_ids.push(cid);
            }
        }
    }

    let mut gacha_guarantees = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT gacha_guarantee_master_id, handler, card_set_sql FROM s_gacha_guarantee",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            let (id, handler, sql) = row?;
            let guaranteed_cards: HashSet<i32> = match sql.as_str() {
                "card_rarity_type = 30" => master
                    .cards
                    .values()
                    .filter(|c| c.card_rarity_type == 30)
                    .map(|c| c.id)
                    .collect(),
                "card_rarity_type >= 20" => master
                    .cards
                    .values()
                    .filter(|c| c.card_rarity_type >= 20)
                    .map(|c| c.id)
                    .collect(),
                "passive_skill_slot == 2" => master
                    .cards
                    .values()
                    .filter(|c| c.passive_skill_slot == 2)
                    .map(|c| c.id)
                    .collect(),
                _ => HashSet::new(),
            };
            gacha_guarantees.insert(
                id,
                GachaGuaranteeData {
                    gacha_guarantee_master_id: id,
                    handler,
                    card_set_sql: sql,
                    guaranteed_cards,
                },
            );
        }
    }

    let mut gachas = HashMap::new();
    let mut gacha_list = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT gacha_master_id, client_gacha, gacha_groups, draw_guarantees FROM s_gacha",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })? {
            let (id, cg, gg, dg) = row?;
            let entry = ServerGachaEntry {
                gacha_master_id: id,
                client_gacha: serde_json::from_str(&cg)?,
                gacha_groups: serde_json::from_str(&gg)?,
                draw_guarantees: serde_json::from_str(&dg)?,
            };
            gachas.insert(id, entry.clone());
            gacha_list.push(entry);
        }
    }

    let mut trades = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT trade_id, raw_json FROM s_trade")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?)))? {
            let (id, raw) = row?;
            trades.insert(
                id,
                ServerTradeEntry {
                    trade_id: id,
                    raw_json: serde_json::from_str(&raw)?,
                },
            );
        }
    }

    let mut trade_products = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT product_id, trade_id, source_amount, contents_json FROM s_trade_product",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, i32>(2)?,
                r.get::<_, String>(3)?,
            ))
        })? {
            let (pid, tid, amt, cj) = row?;
            trade_products.insert(
                pid,
                ServerTradeProduct {
                    product_id: pid,
                    trade_id: tid,
                    source_amount: amt,
                    contents: serde_json::from_str(&cj)?,
                },
            );
        }
    }

    let mut ng_words = HashSet::new();
    {
        let mut stmt = conn.prepare("SELECT word FROM s_ng_word")?;
        for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
            ng_words.insert(row?);
        }
    }

    let mut lb_rewards: HashMap<i32, HashMap<i32, Vec<ContentRow>>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT login_bonus_id, day, content_type, content_id, content_amount \
             FROM s_login_bonus_reward_content",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                r.get::<_, i32>(1)?,
                ContentRow {
                    content_type: r.get(2)?,
                    content_id: r.get(3)?,
                    content_amount: r.get(4)?,
                },
            ))
        })? {
            let (bid, day, c) = row?;
            lb_rewards.entry(bid).or_default().entry(day).or_default().push(c);
        }
    }

    let mut login_bonuses = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT login_bonus_id, login_bonus_type, start_at, end_at, background_id, \
             whiteboard_texture_asset, handler, handler_config FROM s_login_bonus",
        )?;
        for row in stmt.query_map([], |r| {
            let id: i32 = r.get(0)?;
            Ok(LoginBonusData {
                login_bonus_id: id,
                login_bonus_type: r.get(1)?,
                start_at: r.get(2)?,
                end_at: r.get(3)?,
                background_id: r.get(4)?,
                whiteboard_texture_asset: r.get(5)?,
                handler: r.get(6)?,
                handler_config: r.get(7)?,
                day_rewards: HashMap::new(),
            })
        })? {
            let mut lb = row?;
            if let Some(r) = lb_rewards.remove(&lb.login_bonus_id) {
                lb.day_rewards = r;
            }
            login_bonuses.insert(lb.login_bonus_id, lb);
        }
    }

    let mut server_dictionaries: HashMap<String, HashMap<String, String>> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT lang, id, message FROM s_dictionary")?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            let (lang, id, msg) = row?;
            server_dictionaries.entry(lang).or_default().insert(id, msg);
        }
    }

    let mut dt_members: HashMap<(String, i32), Vec<i32>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT lang, daily_theater_id, member_master_id FROM s_daily_theater_member \
             ORDER BY member_master_id",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, i32>(2)?,
            ))
        })? {
            let (lang, tid, mid) = row?;
            dt_members.entry((lang, tid)).or_default().push(mid);
        }
    }

    let mut daily_theaters: HashMap<String, HashMap<i32, DailyTheaterData>> = HashMap::new();
    let mut latest_daily_theater_id: HashMap<String, i32> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT lang, daily_theater_id, year, month, day, title, detail_text, published_at \
             FROM s_daily_theater",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, i32>(2)?,
                r.get::<_, i32>(3)?,
                r.get::<_, i32>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
            ))
        })? {
            let (lang, tid, year, month, day, title, detail_text, published_at) = row?;
            let members = dt_members
                .remove(&(lang.clone(), tid))
                .unwrap_or_default();
            let entry = latest_daily_theater_id.entry(lang.clone()).or_insert(0);
            if tid > *entry {
                *entry = tid;
            }
            daily_theaters.entry(lang.clone()).or_default().insert(
                tid,
                DailyTheaterData {
                    lang,
                    daily_theater_id: tid,
                    year,
                    month,
                    day,
                    title,
                    detail_text,
                    published_at,
                    members,
                },
            );
        }
    }

    Ok(ServerData {
        gachas,
        gacha_list,
        gacha_groups,
        gacha_guarantees,
        trades,
        trade_products,
        ng_words,
        login_bonuses,
        server_dictionaries,
        daily_theaters,
        latest_daily_theater_id,
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use idolfestive_core::DataSourceMode;

    #[test]
    fn clean_room_defaults_seed_gachas_and_trades_without_init_jsons_dir() {
        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_clean_room_serverdata_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("static")).unwrap();
        fs::create_dir_all(tmp.join("assets/db/gl")).unwrap();
        fs::write(tmp.join("privatekey.pem"), "dummy").unwrap();
        fs::write(tmp.join("publickey.pem"), "dummy").unwrap();

        let paths = ResolvedPaths::resolve(&tmp, None, DataSourceMode::RealStatic)
            .expect("resolve without server init jsons");
        assert!(paths.server_init_jsons_dir.is_none());

        let master = SharedMasterdata::default();
        let data = ServerData::init_and_load(&paths, &master, true)
            .expect("clean-room serverdata seeds cleanly");

        // Tutorial Scouting (999999), All-Stars (100001), school banners, and UR Guaranteed (100005).
        assert!(data.gachas.contains_key(&999_999));
        assert!(data.gachas.contains_key(&100_001));
        assert!(data.gachas.contains_key(&100_005));
        assert_eq!(data.gachas.len(), 6);
        assert_eq!(data.gacha_groups.len(), 9);

        // Gold Exchange (1200, required for All Stars Pass injection) and Radiance Exchange (1800).
        assert!(data.trades.contains_key(&1200));
        assert!(data.trades.contains_key(&1800));
        assert_eq!(data.trade_products.len(), 18);
        assert!(data.ng_words.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
