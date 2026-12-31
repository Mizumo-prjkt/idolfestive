use crate::dictionary::Dictionary;
use crate::masterdata::ContentRow;
use idolfestive_core::enums::*;
use idolfestive_core::resolver::ResolvedPaths;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMemberNameAsset {
    pub member_master_id: i32,
    pub main_name_top_asset_path: String,
    pub main_name_bottom_asset_path: String,
    pub sub_name_top_asset_path: String,
    pub sub_name_bottom_asset_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventTopicRewardRow {
    pub display_order: i32,
    pub reward_card_id: i32,
    pub reward_card_amount: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventBonusPopupCardRow {
    pub card_matser_id: i32,
    pub display_line: i32,
    pub display_order: i32,
    pub is_gacha: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRankingRewardTier {
    pub ranking_reward_master_id: i32,
    pub upper_rank: i32,
    pub lower_rank: Option<i32>,
    pub reward_group_id: i32,
    pub ranking_result_prize_type: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRewardRow {
    pub reward_group_id: i32,
    pub reward_content: ContentRow,
    pub display_order: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMarathonBoardThing {
    pub event_marathon_board_position_type: i32,
    pub position: i32,
    pub add_story_number: i32,
    pub priority: i32,
    pub image_thumbnail_asset_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMarathonPointRewardTier {
    pub required_point: i32,
    pub reward_group_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMarathonDef {
    pub event_id: i32,
    pub event_names: HashMap<String, String>,
    pub booster_item_id: i32,
    pub title_image_path: Option<String>,
    pub background_image_path: Option<String>,
    pub board_base_image_path: Option<String>,
    pub board_deco_image_path: Option<String>,
    pub bgm_asset_path: Option<String>,
    pub gacha_master_id: i32,
    pub rule_description_pages: Vec<String>,
    pub board_memos: Vec<EventMarathonBoardThing>,
    pub board_pictures: Vec<EventMarathonBoardThing>,
    pub total_topic_rewards: Vec<EventTopicRewardRow>,
    pub ranking_topic_rewards: Vec<EventTopicRewardRow>,
    pub bonus_popup_order_cards: Vec<EventBonusPopupCardRow>,
    pub point_rewards: Vec<EventMarathonPointRewardTier>,
    pub ranking_rewards: Vec<EventRankingRewardTier>,
    pub reward_rows: Vec<EventRewardRow>,
    pub reward_groups: HashMap<i32, Vec<ContentRow>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMiningStillCell {
    pub thumbnail_cell_id: i32,
    pub add_story_number: i32,
    pub priority: i32,
    pub image_thumbnail_asset_path: String,
    pub is_popup: bool,
    pub popup_image_thumbnail_asset_path: String,
    pub popup_comment: Option<String>,
    pub is_big: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMiningStillSubCell {
    pub panel_set_id: i32,
    pub thumbnail_cell_id: i32,
    pub priority: i32,
    pub image_thumbnail_asset_path: String,
    pub is_popup: bool,
    pub popup_image_thumbnail_asset_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMiningAnimationCell {
    pub thumbnail_cell_id: i32,
    pub is_gacha: bool,
    pub movie_asset_path: String,
    pub is_popup: bool,
    pub popup_movie_asset_path: String,
    pub popup_comment: Option<String>,
    pub is_big: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMiningTradeProductDef {
    pub product_id: i32,
    pub source_amount: i32,
    pub stock_amount: Option<i32>,
    pub content: ContentRow,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMiningDef {
    pub event_id: i32,
    pub event_point_master_id: i32,
    pub title_image_path: String,
    pub background_image_path: String,
    pub bgm_asset_path: String,
    pub gacha_master_id: i32,
    pub competition_live_ids: Vec<i32>,
    pub selection_amount: i32,
    pub rule_description_pages: Vec<String>,
    pub voltage_ranking_topic_reward_asset_path: String,
    pub point_ranking_topic_rewards: Vec<EventTopicRewardRow>,
    pub bonus_popup_order_cards: Vec<EventBonusPopupCardRow>,
    pub point_ranking_rewards: Vec<EventRankingRewardTier>,
    pub voltage_ranking_rewards: Vec<EventRankingRewardTier>,
    pub reward_rows: Vec<EventRewardRow>,
    pub reward_groups: HashMap<i32, Vec<ContentRow>>,
    pub still_cells: Vec<EventMiningStillCell>,
    pub still_sub_cells: Vec<EventMiningStillSubCell>,
    pub event_animation: Option<EventMiningAnimationCell>,
    pub gacha_animations: Vec<EventMiningAnimationCell>,
    pub trade_products: Vec<EventMiningTradeProductDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventSummary {
    pub event_id: i32,
    pub event_type: i32,
    pub name: String,
    pub order_index: i32,
    pub reward_count: usize,
    pub competition_songs: usize,
    pub trade_product_count: usize,
    #[serde(default)]
    pub featured_members: Vec<String>,
}

impl EventSummary {
    pub fn type_label(&self) -> &'static str {
        match self.event_type {
            EVENT_TYPE1_MARATHON => "Story Event",
            EVENT_TYPE1_MINING => "Exchange Event",
            _ => "Event",
        }
    }
}

fn unescape_dict_entities(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// Extracts the quoted official event title from an emblem description such as
/// `A Title for placing at 1 for &quot;Hot Spring Rhapsody&quot;.` or JP/ZH `「...」`/`『...』`.
fn extract_event_title_from_emblem_desc(raw: &str) -> Option<String> {
    let text = unescape_dict_entities(raw);
    for (open, close) in [('"', '"'), ('「', '」'), ('『', '』')] {
        if let Some(start) = text.find(open) {
            let rest = &text[start + open.len_utf8()..];
            if let Some(end) = rest.find(close) {
                let candidate = rest[..end].trim();
                if !candidate.is_empty() {
                    return Some(candidate.to_string());
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, Default)]
pub struct EventCatalog {
    pub event_order: Vec<i32>,
    pub member_name_assets: HashMap<i32, EventMemberNameAsset>,
    pub marathons: HashMap<i32, EventMarathonDef>,
    pub minings: HashMap<i32, EventMiningDef>,
    pub source_dir: Option<PathBuf>,
}

impl EventCatalog {
    pub fn load(paths: &ResolvedPaths) -> Self {
        let Some(event_dir) = discover_event_dir(paths) else {
            warn!("No assets/event directory discovered; live event catalog will be empty");
            return Self::default();
        };

        let event_order: Vec<i32> = fs::read_to_string(event_dir.join("event_order.json"))
            .ok()
            .and_then(|raw| serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();

        let member_name_assets: HashMap<i32, EventMemberNameAsset> =
            fs::read_to_string(event_dir.join("event_member_name.json"))
                .ok()
                .and_then(|raw| {
                    serde_json::from_str::<Vec<EventMemberNameAsset>>(
                        raw.trim_start_matches('\u{feff}'),
                    )
                    .ok()
                })
                .unwrap_or_default()
                .into_iter()
                .map(|m| (m.member_master_id, m))
                .collect();

        let mut marathons = HashMap::new();
        let marathon_root = event_dir.join("marathon");
        if let Ok(entries) = fs::read_dir(&marathon_root) {
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                match load_marathon_dir(&entry.path()) {
                    Ok(def) => {
                        marathons.insert(def.event_id, def);
                    }
                    Err(err) => {
                        warn!(path = %entry.path().display(), error = %err, "Failed loading Marathon event dir");
                    }
                }
            }
        }

        let mut minings = HashMap::new();
        let mining_root = event_dir.join("mining");
        if let Ok(entries) = fs::read_dir(&mining_root) {
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                match load_mining_dir(&entry.path()) {
                    Ok(def) => {
                        minings.insert(def.event_id, def);
                    }
                    Err(err) => {
                        warn!(path = %entry.path().display(), error = %err, "Failed loading Mining event dir");
                    }
                }
            }
        }

        info!(
            dir = %event_dir.display(),
            marathons = marathons.len(),
            minings = minings.len(),
            member_assets = member_name_assets.len(),
            "Loaded official SIFAS event catalog"
        );

        Self {
            event_order,
            member_name_assets,
            marathons,
            minings,
            source_dir: Some(event_dir),
        }
    }

    pub fn total_count(&self) -> usize {
        self.marathons.len() + self.minings.len()
    }

    pub fn event_type_of(&self, event_id: i32) -> Option<i32> {
        if self.marathons.contains_key(&event_id) {
            Some(EVENT_TYPE1_MARATHON)
        } else if self.minings.contains_key(&event_id) {
            Some(EVENT_TYPE1_MINING)
        } else {
            None
        }
    }

    pub fn event_name(&self, event_id: i32, lang: &str, dict: &Dictionary) -> String {
        if let Some(m) = self.marathons.get(&event_id) {
            if let Some(n) = m
                .event_names
                .get(lang)
                .or_else(|| m.event_names.get("en"))
                .or_else(|| m.event_names.get("ja"))
                .or_else(|| m.event_names.values().next())
            {
                return n.clone();
            }
        }
        if self.minings.contains_key(&event_id) {
            // 1. Official GL/JP client dictionary stores Exchange Event titles inside the #1 ranking emblem description.
            let emblem_key = format!("k.m_dic_emblem_description_1{}01", event_id);
            if let Some(desc) = dict.try_resolve(&emblem_key)
                && let Some(title) = extract_event_title_from_emblem_desc(&desc)
            {
                return title;
            }
            // 2. Optional silent fallback if a custom dictionary defines m.event_mining_title_<id>.
            let direct_key = format!("m.event_mining_title_{}", event_id);
            if let Some(title) = dict.try_resolve(&direct_key) {
                return unescape_dict_entities(&title);
            }
            return format!("Exchange Event #{}", event_id);
        }
        format!("Event #{}", event_id)
    }

    pub fn ordered_summaries(
        &self,
        lang: &str,
        dict: &Dictionary,
        master: &crate::masterdata::SharedMasterdata,
    ) -> Vec<EventSummary> {
        let mut order_map: HashMap<i32, i32> = HashMap::new();
        for (idx, &id) in self.event_order.iter().enumerate() {
            order_map.insert(id, (idx + 1) as i32);
        }
        let resolve_featured = |topic_rows: &[EventTopicRewardRow]| -> Vec<String> {
            let mut names = Vec::new();
            for row in topic_rows {
                let Some(card) = master.cards.get(&row.reward_card_id) else {
                    continue;
                };
                let Some(member) = master.members.get(&card.member_m_id) else {
                    continue;
                };
                let Some(full) = dict.try_resolve(&member.name_key) else {
                    continue;
                };
                let short = full.split_whitespace().next().unwrap_or(&full).to_string();
                if !short.is_empty() && !names.contains(&short) {
                    names.push(short);
                }
            }
            names
        };
        let mut items = Vec::with_capacity(self.total_count());
        for m in self.marathons.values() {
            let mut featured = resolve_featured(&m.ranking_topic_rewards);
            for name in resolve_featured(&m.total_topic_rewards) {
                if !featured.contains(&name) {
                    featured.push(name);
                }
            }
            items.push(EventSummary {
                event_id: m.event_id,
                event_type: EVENT_TYPE1_MARATHON,
                name: self.event_name(m.event_id, lang, dict),
                order_index: *order_map.get(&m.event_id).unwrap_or(&m.event_id),
                reward_count: m.point_rewards.len(),
                competition_songs: 0,
                trade_product_count: 0,
                featured_members: featured,
            });
        }
        for m in self.minings.values() {
            let featured = resolve_featured(&m.point_ranking_topic_rewards);
            items.push(EventSummary {
                event_id: m.event_id,
                event_type: EVENT_TYPE1_MINING,
                name: self.event_name(m.event_id, lang, dict),
                order_index: *order_map.get(&m.event_id).unwrap_or(&m.event_id),
                reward_count: m.point_ranking_rewards.len(),
                competition_songs: m.competition_live_ids.len(),
                trade_product_count: m.trade_products.len(),
                featured_members: featured,
            });
        }
        items.sort_by_key(|s| (s.order_index, s.event_id));
        items
    }
}

fn discover_event_dir(paths: &ResolvedPaths) -> Option<PathBuf> {
    let assets_db = &paths.assets_db_root.canonical_path;
    let mut candidates: Vec<PathBuf> = vec![paths.workspace_root.join("assets").join("event")];
    if let Some(assets_root) = assets_db.parent() {
        candidates.push(assets_root.join("event"));
    }
    for dir in candidates {
        if dir.join("marathon").is_dir() || dir.join("mining").is_dir() {
            return Some(dir);
        }
    }
    None
}

/// RFC-4180-compatible CSV parser handling UTF-8 BOM, CRLF, and quoted commas (e.g. `"d,'"`).
pub fn parse_csv_rows(raw: &str, skip_header: bool) -> Vec<Vec<String>> {
    let cleaned = raw.trim_start_matches('\u{feff}');
    let mut rows = Vec::new();
    let mut first = true;
    for line in cleaned.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.trim().is_empty() {
            continue;
        }
        if first && skip_header {
            first = false;
            continue;
        }
        first = false;
        rows.push(parse_csv_line(trimmed));
    }
    rows
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(ch);
            }
        } else if ch == '"' && cur.is_empty() {
            in_quotes = true;
        } else if ch == ',' {
            fields.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    fields.push(cur.trim().to_string());
    fields
}

fn read_csv(path: &Path) -> Vec<Vec<String>> {
    fs::read_to_string(path)
        .map(|raw| parse_csv_rows(&raw, true))
        .unwrap_or_default()
}

fn parse_i32(fields: &[String], idx: usize) -> i32 {
    fields
        .get(idx)
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(0)
}

fn parse_opt_i32(fields: &[String], idx: usize) -> Option<i32> {
    let s = fields.get(idx)?.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("null") {
        None
    } else {
        s.parse::<i32>().ok()
    }
}

fn parse_bool_flag(fields: &[String], idx: usize) -> bool {
    fields
        .get(idx)
        .is_some_and(|s| matches!(s.trim(), "1" | "true" | "TRUE" | "True"))
}

fn parse_opt_str(fields: &[String], idx: usize) -> Option<String> {
    let s = fields.get(idx)?.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("null") {
        None
    } else {
        Some(s.to_string())
    }
}

#[derive(Deserialize)]
struct RawMarathonMain {
    event_id: i32,
    #[serde(default)]
    event_name: HashMap<String, String>,
    booster_item_id: i32,
    title_image_path: Option<String>,
    background_image_path: Option<String>,
    board_base_image_path: Option<String>,
    board_deco_image_path: Option<String>,
    bgm_asset_path: Option<String>,
    #[serde(default)]
    gacha_master_id: i32,
    #[serde(default)]
    rule_description_pages_asset_path: Vec<String>,
}

fn build_ranking_tiers_and_rewards(
    event_id: i32,
    base_offset: i32,
    rows: &[Vec<String>],
    reward_rows: &mut Vec<EventRewardRow>,
    reward_groups: &mut HashMap<i32, Vec<ContentRow>>,
) -> Vec<EventRankingRewardTier> {
    let mut tiers = Vec::new();
    let n = rows.len();
    let mut i = 0usize;
    let mut order = 0i32;
    while i < n {
        let upper_rank = parse_i32(&rows[i], 0);
        let mut j = i;
        while j + 1 < n && parse_i32(&rows[j + 1], 0) == upper_rank {
            j += 1;
        }
        order += 1;
        let master_id = event_id * 10_000 + base_offset + order;
        let lower_rank = if j + 1 < n {
            Some(parse_i32(&rows[j + 1], 0) - 1)
        } else {
            None
        };
        let prize_type = parse_i32(&rows[i], 4);
        tiers.push(EventRankingRewardTier {
            ranking_reward_master_id: master_id,
            upper_rank,
            lower_rank,
            reward_group_id: master_id,
            ranking_result_prize_type: prize_type,
        });
        for (k, row) in rows[i..=j].iter().enumerate() {
            let content = ContentRow {
                content_type: parse_i32(row, 1),
                content_id: parse_i32(row, 2),
                content_amount: parse_i32(row, 3),
            };
            let display_order = ((j - i) - k + 1) as i32;
            reward_rows.push(EventRewardRow {
                reward_group_id: master_id,
                reward_content: content,
                display_order,
            });
            reward_groups.entry(master_id).or_default().push(content);
        }
        i = j + 1;
    }
    tiers
}

fn load_marathon_dir(dir: &Path) -> anyhow::Result<EventMarathonDef> {
    let raw = fs::read_to_string(dir.join("main.json"))?;
    let main: RawMarathonMain = serde_json::from_str(raw.trim_start_matches('\u{feff}'))?;
    let event_id = main.event_id;

    let mut board_memos = Vec::new();
    let mut board_pictures = Vec::new();
    for r in read_csv(&dir.join("board.csv")) {
        let item = EventMarathonBoardThing {
            event_marathon_board_position_type: parse_i32(&r, 0),
            position: parse_i32(&r, 1),
            add_story_number: parse_i32(&r, 2),
            priority: parse_i32(&r, 3),
            image_thumbnail_asset_path: r.get(4).cloned().unwrap_or_default(),
        };
        if item.event_marathon_board_position_type == EVENT_MARATHON_BOARD_POSITION_TYPE_MEMO {
            board_memos.push(item);
        } else {
            board_pictures.push(item);
        }
    }
    board_memos.sort_by_key(|x| x.priority);
    board_pictures.sort_by_key(|x| x.priority);

    let parse_topics = |name: &str| -> Vec<EventTopicRewardRow> {
        let mut out: Vec<EventTopicRewardRow> = read_csv(&dir.join(name))
            .into_iter()
            .map(|r| EventTopicRewardRow {
                display_order: parse_i32(&r, 0),
                reward_card_id: parse_i32(&r, 1),
                reward_card_amount: parse_i32(&r, 2),
            })
            .collect();
        out.sort_by_key(|x| x.display_order);
        out
    };
    let total_topic_rewards = parse_topics("total_topic_reward.csv");
    let ranking_topic_rewards = parse_topics("ranking_topic_reward.csv");

    let bonus_popup_order_cards: Vec<EventBonusPopupCardRow> =
        read_csv(&dir.join("bonus_popup_order.csv"))
            .into_iter()
            .map(|r| EventBonusPopupCardRow {
                card_matser_id: parse_i32(&r, 0),
                display_line: parse_i32(&r, 1),
                display_order: parse_i32(&r, 2),
                is_gacha: parse_bool_flag(&r, 3),
            })
            .collect();

    let mut point_rewards = Vec::new();
    let mut reward_rows = Vec::new();
    let mut reward_groups: HashMap<i32, Vec<ContentRow>> = HashMap::new();
    for (idx, r) in read_csv(&dir.join("point_reward.csv")).into_iter().enumerate() {
        let group_id = event_id * 10_000 + 1 + idx as i32;
        let required_point = parse_i32(&r, 0);
        let content = ContentRow {
            content_type: parse_i32(&r, 1),
            content_id: parse_i32(&r, 2),
            content_amount: parse_i32(&r, 3),
        };
        point_rewards.push(EventMarathonPointRewardTier {
            required_point,
            reward_group_id: group_id,
        });
        reward_rows.push(EventRewardRow {
            reward_group_id: group_id,
            reward_content: content,
            display_order: 0,
        });
        reward_groups.entry(group_id).or_default().push(content);
    }
    point_rewards.sort_by_key(|p| p.required_point);

    let ranking_csv = read_csv(&dir.join("ranking_reward.csv"));
    let ranking_rewards = build_ranking_tiers_and_rewards(
        event_id,
        1000,
        &ranking_csv,
        &mut reward_rows,
        &mut reward_groups,
    );
    reward_rows.sort_by_key(|r| (r.reward_group_id, r.display_order));

    Ok(EventMarathonDef {
        event_id,
        event_names: main.event_name,
        booster_item_id: main.booster_item_id,
        title_image_path: main.title_image_path,
        background_image_path: main.background_image_path,
        board_base_image_path: main.board_base_image_path,
        board_deco_image_path: main.board_deco_image_path,
        bgm_asset_path: main.bgm_asset_path,
        gacha_master_id: main.gacha_master_id,
        rule_description_pages: main.rule_description_pages_asset_path,
        board_memos,
        board_pictures,
        total_topic_rewards,
        ranking_topic_rewards,
        bonus_popup_order_cards,
        point_rewards,
        ranking_rewards,
        reward_rows,
        reward_groups,
    })
}

#[derive(Deserialize)]
struct RawMiningMain {
    event_id: i32,
    title_image_path: String,
    background_image_path: String,
    bgm_asset_path: String,
    #[serde(default)]
    gacha_master_id: i32,
    #[serde(default)]
    event_competition_live_ids: Vec<i32>,
    #[serde(default)]
    event_competition_selection_amount: i32,
    #[serde(default)]
    rule_description_pages_asset_path: Vec<String>,
    #[serde(default)]
    voltage_ranking_topic_reward_asset_path: String,
}

fn load_mining_dir(dir: &Path) -> anyhow::Result<EventMiningDef> {
    let raw = fs::read_to_string(dir.join("main.json"))?;
    let main: RawMiningMain = serde_json::from_str(raw.trim_start_matches('\u{feff}'))?;
    let event_id = main.event_id;

    let mut point_ranking_topic_rewards: Vec<EventTopicRewardRow> =
        read_csv(&dir.join("point_ranking_topic_reward.csv"))
            .into_iter()
            .map(|r| EventTopicRewardRow {
                display_order: parse_i32(&r, 0),
                reward_card_id: parse_i32(&r, 1),
                reward_card_amount: parse_i32(&r, 2),
            })
            .collect();
    point_ranking_topic_rewards.sort_by_key(|x| x.display_order);

    let mut bonus_popup_order_cards: Vec<EventBonusPopupCardRow> =
        read_csv(&dir.join("bonus_popup_order.csv"))
            .into_iter()
            .map(|r| EventBonusPopupCardRow {
                card_matser_id: parse_i32(&r, 0),
                display_line: parse_i32(&r, 1),
                display_order: parse_i32(&r, 2),
                is_gacha: parse_bool_flag(&r, 3),
            })
            .collect();
    bonus_popup_order_cards.sort_by_key(|x| x.display_order);

    let mut reward_rows = Vec::new();
    let mut reward_groups: HashMap<i32, Vec<ContentRow>> = HashMap::new();
    let point_csv = read_csv(&dir.join("point_ranking_reward.csv"));
    let point_ranking_rewards = build_ranking_tiers_and_rewards(
        event_id,
        1000,
        &point_csv,
        &mut reward_rows,
        &mut reward_groups,
    );
    let voltage_csv = read_csv(&dir.join("voltage_ranking_reward.csv"));
    let voltage_ranking_rewards = build_ranking_tiers_and_rewards(
        event_id,
        2000,
        &voltage_csv,
        &mut reward_rows,
        &mut reward_groups,
    );
    reward_rows.sort_by_key(|r| (r.reward_group_id, r.display_order));

    let mut event_animation = None;
    let mut gacha_animations = Vec::new();
    for r in read_csv(&dir.join("top_animation_cell.csv")) {
        let cell = EventMiningAnimationCell {
            thumbnail_cell_id: parse_i32(&r, 0),
            is_gacha: parse_bool_flag(&r, 1),
            movie_asset_path: r.get(2).cloned().unwrap_or_default(),
            is_popup: parse_bool_flag(&r, 3),
            popup_movie_asset_path: r.get(4).cloned().unwrap_or_default(),
            popup_comment: parse_opt_str(&r, 5),
            is_big: parse_bool_flag(&r, 6),
        };
        if cell.is_gacha {
            gacha_animations.push(cell);
        } else {
            event_animation = Some(cell);
        }
    }

    let mut still_cells: Vec<EventMiningStillCell> = read_csv(&dir.join("top_still_cell.csv"))
        .into_iter()
        .map(|r| EventMiningStillCell {
            thumbnail_cell_id: parse_i32(&r, 0),
            add_story_number: parse_i32(&r, 1),
            priority: parse_i32(&r, 2),
            image_thumbnail_asset_path: r.get(3).cloned().unwrap_or_default(),
            is_popup: parse_bool_flag(&r, 4),
            popup_image_thumbnail_asset_path: r.get(5).cloned().unwrap_or_default(),
            popup_comment: parse_opt_str(&r, 6),
            is_big: parse_bool_flag(&r, 7),
        })
        .collect();
    still_cells.sort_by_key(|c| c.add_story_number);

    let mut still_sub_cells: Vec<EventMiningStillSubCell> =
        read_csv(&dir.join("top_still_sub_cell.csv"))
            .into_iter()
            .map(|r| EventMiningStillSubCell {
                panel_set_id: parse_i32(&r, 0),
                thumbnail_cell_id: parse_i32(&r, 1),
                priority: parse_i32(&r, 2),
                image_thumbnail_asset_path: r.get(3).cloned().unwrap_or_default(),
                is_popup: parse_bool_flag(&r, 4),
                popup_image_thumbnail_asset_path: r.get(5).cloned().unwrap_or_default(),
            })
            .collect();
    still_sub_cells.sort_by_key(|c| c.thumbnail_cell_id);

    let mut trade_products: Vec<EventMiningTradeProductDef> =
        read_csv(&dir.join("trade_product.csv"))
            .into_iter()
            .map(|r| EventMiningTradeProductDef {
                product_id: parse_i32(&r, 0),
                source_amount: parse_i32(&r, 1),
                stock_amount: parse_opt_i32(&r, 2),
                content: ContentRow {
                    content_type: parse_i32(&r, 3),
                    content_id: parse_i32(&r, 4),
                    content_amount: parse_i32(&r, 5),
                },
            })
            .collect();
    trade_products.sort_by_key(|p| p.product_id);

    Ok(EventMiningDef {
        event_id,
        event_point_master_id: event_id - 11_000,
        title_image_path: main.title_image_path,
        background_image_path: main.background_image_path,
        bgm_asset_path: main.bgm_asset_path,
        gacha_master_id: main.gacha_master_id,
        competition_live_ids: main.event_competition_live_ids,
        selection_amount: main.event_competition_selection_amount.max(1),
        rule_description_pages: main.rule_description_pages_asset_path,
        voltage_ranking_topic_reward_asset_path: main.voltage_ranking_topic_reward_asset_path,
        point_ranking_topic_rewards,
        bonus_popup_order_cards,
        point_ranking_rewards,
        voltage_ranking_rewards,
        reward_rows,
        reward_groups,
        still_cells,
        still_sub_cells,
        event_animation,
        gacha_animations,
        trade_products,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_event_titles_from_emblem_descriptions() {
        assert_eq!(
            extract_event_title_from_emblem_desc(
                "A Title for placing at 1 for &quot;Hot Spring Rhapsody&quot;."
            ),
            Some("Hot Spring Rhapsody".to_string())
        );
        assert_eq!(
            extract_event_title_from_emblem_desc(
                "A Title for placing at 1 for &quot;Flowers for Valentine&apos;s&quot;."
            ),
            Some("Flowers for Valentine's".to_string())
        );
        assert_eq!(
            extract_event_title_from_emblem_desc("イベント「スイートドリーミング」1位の称号"),
            Some("スイートドリーミング".to_string())
        );
        assert_eq!(extract_event_title_from_emblem_desc("No quotes here"), None);
    }
}
