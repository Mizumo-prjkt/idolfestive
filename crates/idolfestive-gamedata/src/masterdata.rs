use anyhow::{Context, Result};
use idolfestive_core::PhaseTimer;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentRow {
    pub content_type: i32,
    pub content_id: i32,
    pub content_amount: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CardRarityData {
    pub card_rarity_type: i32,
    pub max_level: i32,
    pub plus_level: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CardLevelEntry {
    pub level: i32,
    pub exp: i32,
    pub game_money: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CardData {
    pub id: i32,
    pub member_m_id: i32,
    pub card_rarity_type: i32,
    pub card_attribute: i32,
    pub role: i32,
    pub training_tree_m_id: i32,
    pub passive_skill_slot: i32,
    pub max_passive_skill_slot: i32,
    pub normal_name_key: String,
    pub awakened_name_key: String,
    pub normal_image_asset_path: String,
    pub awakened_image_asset_path: String,
    pub grade_up_items: HashMap<i32, Vec<ContentRow>>,
}

impl CardData {
    pub fn image_asset_path(&self, awakened: bool) -> &str {
        if awakened && !self.awakened_image_asset_path.is_empty() {
            &self.awakened_image_asset_path
        } else if !self.normal_image_asset_path.is_empty() {
            &self.normal_image_asset_path
        } else {
            &self.awakened_image_asset_path
        }
    }

    pub fn name_key(&self, awakened: bool) -> &str {
        if awakened && !self.awakened_name_key.is_empty() {
            &self.awakened_name_key
        } else if !self.normal_name_key.is_empty() {
            &self.normal_name_key
        } else {
            &self.awakened_name_key
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberInitData {
    pub suit_m_id: i32,
    pub custom_background_m_id: i32,
    pub love_level: i32,
    pub love_point: i32,
    pub love_point_limit: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberData {
    pub id: i32,
    pub member_group: i32,
    pub school_grade: i32,
    pub name_key: String,
    pub birth_month: i32,
    pub birth_day: i32,
    pub member_unit: i32,
    pub init: MemberInitData,
    pub love_level_rewards: HashMap<i32, Vec<ContentRow>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberLovePanelBonus {
    pub bonus_type: i32,
    pub bonus_value: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberLovePanelData {
    pub id: i32,
    pub love_level_master_love_level: i32,
    pub member_master_id: i32,
    pub next_panel_id: Option<i32>,
    pub bonuses: Vec<MemberLovePanelBonus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberLovePanelCellData {
    pub id: i32,
    pub panel_index: i32,
    pub member_love_panel_master_id: i32,
    pub bonus_type: i32,
    pub bonus_value: i32,
    pub source_contents: Vec<ContentRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SuitData {
    pub id: i32,
    pub member_m_id: i32,
    pub name_key: String,
    pub suit_release_route: i32,
    pub suit_release_value: i32,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct MemberLoginBonusBirthdayData {
    pub id: i32,
    pub suit_master_id: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveData {
    pub live_id: i32,
    pub is_2d_live: bool,
    pub live_member_mapping_id: i32,
    pub name_key: String,
    pub member_group: i32,
    pub member_unit: Option<i32>,
    pub difficulty_ids: Vec<i32>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct LiveMemberMappingEntry {
    pub position: i32,
    pub member_master_id: i32,
    pub is_center: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LivePartyNameData {
    pub id: i32,
    pub role_1: i32,
    pub role_2: i32,
    pub role_3: i32,
    pub name_key: String,
    pub live_party_icon: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveDifficultyMission {
    pub position: i32,
    pub target_type: i32,
    pub target_value: i32,
    pub reward: ContentRow,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveDifficultyGimmick {
    pub id: i32,
    pub trigger_type: i32,
    pub condition_master_id1: i32,
    pub condition_master_id2: Option<i32>,
    pub skill_master_id: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveDifficultyNoteGimmick {
    pub note_id: i32,
    pub note_gimmick_type: i32,
    pub note_gimmick_icon_type: i32,
    pub skill_master_id: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveDifficultyData {
    pub live_difficulty_id: i32,
    pub live_id: i32,
    pub live_difficulty_type: i32,
    pub unlock_pattern: i32,
    pub target_voltage: i32,
    pub note_emit_msec: i32,
    pub consumed_lp: i32,
    pub reward_user_exp: i32,
    pub note_drop_group_id: Option<i32>,
    pub drop_choose_count: i32,
    pub rare_drop_rate: i32,
    pub drop_content_group_id: Option<i32>,
    pub rare_drop_content_group_id: Option<i32>,
    pub additional_drop_max_count: i32,
    pub additional_drop_content_group_id: Option<i32>,
    pub additional_rare_drop_content_group_id: Option<i32>,
    pub bottom_technique: i32,
    pub additional_drop_decay_technique: i32,
    pub reward_base_love_point: i32,
    pub evaluation_s_score: i32,
    pub evaluation_a_score: i32,
    pub evaluation_b_score: i32,
    pub evaluation_c_score: i32,
    pub lose_at_death: bool,
    pub skip_master_id: Option<i32>,
    pub is_count_target: bool,
    pub missions: Vec<LiveDifficultyMission>,
    pub gimmicks: Vec<LiveDifficultyGimmick>,
    pub note_gimmicks: Vec<LiveDifficultyNoteGimmick>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveDropGroupEntry {
    pub drop_color: i32,
    pub drop_count: i32,
    pub drop_content_group_id: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveDropGroupData {
    pub group_id: i32,
    pub entries: Vec<LiveDropGroupEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrainingTreeCellContentData {
    pub id: i32,
    pub cell_id: i32,
    pub training_tree_cell_type: i32,
    pub training_content_no: i32,
    pub required_grade: i32,
    pub item_set_m_id: i32,
    pub sns_coin: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrainingTreeDesignNode {
    pub cell_id: i32,
    pub parent_cell_id: Option<i32>,
    pub parent_branch_type: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrainingTreeMappingData {
    pub id: i32,
    pub cell_content_m_id: i32,
    pub design_m_id: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrainingTreeCardParam {
    pub training_content_no: i32,
    pub training_content_type: i32,
    pub value: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrainingTreeProgressReward {
    pub activate_num: i32,
    pub reward: ContentRow,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrainingTreeData {
    pub id: i32,
    pub mapping_m_id: i32,
    pub card_param_m_id: i32,
    pub params: Vec<TrainingTreeCardParam>,
    pub story_sides: HashMap<i32, i32>,
    pub suit_m_ids: Vec<i32>,
    pub voice_ids: Vec<i32>,
    pub progress_rewards: Vec<TrainingTreeProgressReward>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccessoryGradeData {
    pub grade: i32,
    pub max_level: i32,
    pub passive_skill_1_master_id: Option<i32>,
    pub passive_skill_2_master_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccessoryRarityUpData {
    pub after_accessory_master_id: i32,
    pub rarity_up_group_master_id: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccessoryData {
    pub id: i32,
    pub rarity_type: i32,
    pub attribute: i32,
    pub role: i32,
    pub max_grade: i32,
    pub grades: Vec<AccessoryGradeData>,
    pub level_exp: Vec<i32>,
    pub melt_group_ids: Vec<i32>,
    pub rarity_up: Option<AccessoryRarityUpData>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MissionData {
    pub id: i32,
    pub term: i32,
    pub trigger_type: i32,
    pub trigger_condition_1: i32,
    pub start_at: i64,
    pub end_at: i64,
    pub pickup_type: Option<i32>,
    pub clear_condition_type: i32,
    pub clear_condition_count: i32,
    pub clear_condition_param1: Option<i32>,
    pub complete_mission_num: Option<i32>,
    pub trigger_mission_ids: Vec<i32>,
    pub rewards: Vec<ContentRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BeginnerChallengeData {
    pub id: i32,
    pub cell_set_id: i32,
    pub complete_rewards: Vec<(i32, ContentRow)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BeginnerChallengeCellData {
    pub id: i32,
    pub set_m_id: i32,
    pub clear_condition_type: i32,
    pub clear_condition_count: i32,
    pub clear_condition_param1: Option<i32>,
    pub rewards: Vec<ContentRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StoryMainCellData {
    pub id: i32,
    pub part_id: i32,
    pub chapter_id: i32,
    pub cell_type: i32,
    pub live_difficulty_id: Option<i32>,
    pub hard_live_difficulty_id: Option<i32>,
    pub unlock_live_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StoryMemberData {
    pub id: i32,
    pub member_m_id: i32,
    pub story_no: i32,
    pub love_level: i32,
    pub unlock_live_id: Option<i32>,
    pub rewards: Vec<ContentRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StoryEventDetailRow {
    pub story_event_id: i32,
    pub event_master_id: i32,
    pub story_number: i32,
    pub title_key: String,
    pub description_key: String,
    pub banner_thumbnail_path: String,
    pub detail_thumbnail_path: String,
    pub scenario_script_asset_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TowerCompositionData {
    pub tower_id: i32,
    pub floor_no: i32,
    pub consume_performance: i32,
    pub tower_cell_type: i32,
    pub live_difficulty_id: Option<i32>,
    pub target_voltage: Option<i32>,
    pub clear_reward_id: Option<i32>,
    pub progress_reward_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TowerData {
    pub tower_id: i32,
    pub card_use_limit: i32,
    pub card_recovery_limit: i32,
    pub free_recover_point_max_count: i32,
    pub recover_cost_by_sns_coin: i32,
    pub floors: Vec<TowerCompositionData>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UserRankData {
    pub rank: i32,
    pub exp: i32,
    pub max_lp: i32,
    pub max_ap: i32,
    pub friend_limit: i32,
    pub additional_accessory_limit: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmblemData {
    pub id: i32,
    pub grade: i32,
    pub emblem_type: i32,
    pub clear_condition_type: i32,
    pub clear_condition_param: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct NaviVoiceData {
    pub id: i32,
    pub member_m_id: i32,
    pub release_route: i32,
    pub release_value: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomBackgroundData {
    pub id: i32,
    pub background_id: i32,
    pub release_route: i32,
    pub release_value: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LessonMenuData {
    pub id: i32,
    pub passive_skill_drop_group_id: i32,
    pub drops: Vec<(ContentRow, i32, i32)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveDailyData {
    pub id: i32,
    pub live_id: i32,
    pub limit_count: i32,
    pub max_limit_count_recover: i32,
    pub weekday: i32,
    pub start_at: i64,
    pub end_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberGuildConstantData {
    pub start_at: i64,
    pub love_point_calculation_num: i32,
    pub voltage_calculation_num: i32,
    pub join_condition_point: i32,
    pub join_condition_rank: i32,
    pub daily_limit_point: i32,
    pub support_point: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberGuildPeriodData {
    pub id: i32,
    pub start_at: i64,
    pub end_at: i64,
    pub transfer_start_secs: i64,
    pub transfer_end_secs: i64,
    pub ranking_start_secs: i64,
    pub ranking_end_secs: i64,
    pub one_cycle_secs: i64,
}

/// Shared per-region masterdata loaded once from `masterdata.db` via bulk SQL queries
/// and shared via `Arc` across all languages in that region (en/ko/zh for GL).
#[derive(Default)]
pub struct SharedMasterdata {
    pub region: String,
    pub constant_int: HashMap<i32, i32>,
    pub user_ranks: HashMap<i32, UserRankData>,
    pub user_rank_max: i32,
    pub activity_point_recovery_prices: Vec<(i32, i32)>,
    pub card_rarities: HashMap<i32, CardRarityData>,
    pub card_levels: HashMap<i32, Vec<CardLevelEntry>>,
    pub cards: HashMap<i32, CardData>,
    pub cards_by_member: HashMap<i32, Vec<i32>>,
    pub members: HashMap<i32, MemberData>,
    pub members_by_birthday: HashMap<i32, Vec<i32>>,
    pub member_love_levels: Vec<i32>,
    pub member_love_panels: HashMap<i32, MemberLovePanelData>,
    pub member_love_panel_cells: HashMap<i32, MemberLovePanelCellData>,
    pub suits: HashMap<i32, SuitData>,
    pub emblems: HashMap<i32, EmblemData>,
    pub navi_voices: HashMap<i32, NaviVoiceData>,
    pub custom_backgrounds: HashMap<i32, CustomBackgroundData>,
    pub lives: HashMap<i32, LiveData>,
    pub live_member_mappings: HashMap<i32, Vec<LiveMemberMappingEntry>>,
    pub live_dailies: HashMap<i32, LiveDailyData>,
    pub live_daily_difficulties: HashMap<(i32, i32), (i32, i32)>,
    pub live_party_names: Vec<LivePartyNameData>,
    pub live_difficulties: HashMap<i32, LiveDifficultyData>,
    pub live_drop_groups: HashMap<i32, LiveDropGroupData>,
    pub live_drop_contents: HashMap<i32, Vec<ContentRow>>,
    pub content_type_is_unique: HashMap<i32, bool>,
    pub training_tree_item_sets: HashMap<i32, Vec<ContentRow>>,
    pub training_tree_designs: HashMap<i32, Vec<TrainingTreeDesignNode>>,
    pub training_tree_cell_contents: HashMap<i32, Vec<TrainingTreeCellContentData>>,
    pub training_tree_mappings: HashMap<i32, TrainingTreeMappingData>,
    pub training_trees: HashMap<i32, TrainingTreeData>,
    pub accessories: HashMap<i32, AccessoryData>,
    pub accessory_melt_groups: HashMap<i32, Vec<ContentRow>>,
    pub accessory_rarity_up_groups: HashMap<i32, Vec<ContentRow>>,
    pub accessory_level_up_items: HashMap<i32, (i32, i32, i32, i32)>,
    pub missions: HashMap<i32, MissionData>,
    pub missions_by_condition: HashMap<i32, Vec<i32>>,
    pub missions_by_term: HashMap<i32, Vec<i32>>,
    pub beginner_challenges: HashMap<i32, BeginnerChallengeData>,
    pub beginner_challenge_cells: HashMap<i32, BeginnerChallengeCellData>,
    pub story_main_cells: HashMap<i32, StoryMainCellData>,
    pub story_members: HashMap<i32, StoryMemberData>,
    pub story_event_details: HashMap<i32, (i32, i32, i32)>,
    pub story_event_banners: HashMap<i32, String>,
    pub story_event_stories_by_event: HashMap<i32, Vec<StoryEventDetailRow>>,
    pub event_marathon_bonus_cards: HashMap<i32, HashMap<i32, [i32; 6]>>,
    pub event_marathon_bonus_members: HashMap<i32, HashMap<i32, i32>>,
    pub event_mining_bonus_cards: HashMap<i32, HashMap<i32, [i32; 6]>>,
    pub exchange_event_point_icons: HashMap<i32, String>,
    pub towers: HashMap<i32, TowerData>,
    pub tower_clear_rewards: HashMap<i32, Vec<ContentRow>>,
    pub tower_progress_rewards: HashMap<i32, Vec<ContentRow>>,
    pub lesson_menus: HashMap<i32, LessonMenuData>,
    pub member_guild_constant: Option<MemberGuildConstantData>,
    pub member_guild_period: Option<MemberGuildPeriodData>,
    pub member_guild_cheer_rewards: HashMap<i32, Vec<ContentRow>>,
    pub daily_theater_client_ids: HashMap<String, HashSet<i32>>,
    /// Official All Stars Pass Veteran Bonus rewards indexed by `continue_count` (months 1..=36).
    pub subscription_continue_rewards: HashMap<i32, Vec<ContentRow>>,
    /// Member birthday login bonus scenes (`m_login_bonus_birthday`) indexed by `member_m_id`, newest (`id DESC`) first.
    pub member_login_bonus_birthdays: HashMap<i32, Vec<MemberLoginBonusBirthdayData>>,
}

impl SharedMasterdata {
    pub fn load(region: &str, masterdata_db_path: &Path) -> Result<Self> {
        let timer = PhaseTimer::start(format!("masterdata_load_{}", region));
        let conn = Connection::open_with_flags(masterdata_db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("failed to open {}", masterdata_db_path.display()))?;
        let _ = conn.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA mmap_size=67108864;");

        let constant_int = load_constant_int(&conn)?;
        let (user_ranks, user_rank_max) = load_user_ranks(&conn)?;
        let activity_point_recovery_prices = load_ap_recovery_prices(&conn)?;
        let card_rarities = load_card_rarities(&conn)?;
        let card_levels = load_card_levels(&conn)?;
        let (cards, cards_by_member) = load_cards(&conn)?;
        let member_love_levels = load_member_love_levels(&conn)?;
        let (members, members_by_birthday) = load_members(&conn)?;
        let member_love_panels = load_member_love_panels(&conn)?;
        let member_love_panel_cells = load_member_love_panel_cells(&conn)?;
        let suits = load_suits(&conn)?;
        let emblems = load_emblems(&conn)?;
        let navi_voices = load_navi_voices(&conn)?;
        let custom_backgrounds = load_custom_backgrounds(&conn)?;
        let (mut lives, live_difficulties) = load_lives_and_difficulties(&conn)?;
        for ld in live_difficulties.values() {
            if let Some(live) = lives.get_mut(&ld.live_id) {
                live.difficulty_ids.push(ld.live_difficulty_id);
            }
        }
        let live_member_mappings = load_live_member_mappings(&conn)?;
        let live_dailies = load_live_dailies(&conn)?;
        let live_daily_difficulties = load_live_daily_difficulties(&conn)?;
        let live_party_names = load_live_party_names(&conn)?;
        let live_drop_groups = load_live_drop_groups(&conn)?;
        let live_drop_contents = load_live_drop_contents(&conn)?;
        let content_type_is_unique = load_content_type_settings(&conn)?;
        let training_tree_item_sets = load_training_tree_item_sets(&conn)?;
        let training_tree_designs = load_training_tree_designs(&conn)?;
        let training_tree_cell_contents = load_training_tree_cell_contents(&conn)?;
        let training_tree_mappings = load_training_tree_mappings(&conn)?;
        let training_trees = load_training_trees(&conn)?;
        let accessory_melt_groups = load_content_group_table(&conn, "m_accessory_melt_group")?;
        let accessory_rarity_up_groups =
            load_content_group_table(&conn, "m_accessory_rarity_up_group")?;
        let accessory_level_up_items = load_accessory_level_up_items(&conn)?;
        let accessories = load_accessories(&conn)?;
        let (missions, missions_by_condition, missions_by_term) = load_missions(&conn)?;
        let (beginner_challenges, beginner_challenge_cells) = load_beginner_challenges(&conn)?;
        let story_main_cells = load_story_main_cells(&conn)?;
        let story_members = load_story_members(&conn)?;
        let story_event_details = load_story_event_details(&conn)?;
        let story_event_banners = load_story_event_banners(&conn)?;
        let story_event_stories_by_event = load_story_event_stories_by_event(&conn)?;
        let event_marathon_bonus_cards =
            load_event_bonus_cards(&conn, "m_event_marathon_bonus_card", "event_marathon_master_id")?;
        let event_marathon_bonus_members = load_event_marathon_bonus_members(&conn)?;
        let event_mining_bonus_cards =
            load_event_bonus_cards(&conn, "m_event_mining_bonus_card", "event_mining_master_id")?;
        let exchange_event_point_icons = load_exchange_event_point_icons(&conn)?;
        let towers = load_towers(&conn)?;
        let tower_clear_rewards = load_reward_group(
            &conn,
            "m_tower_clear_reward",
            "tower_clear_reward_id",
        )?;
        let tower_progress_rewards = load_reward_group(
            &conn,
            "m_tower_progress_reward",
            "tower_progress_reward_id",
        )?;
        let lesson_menus = load_lesson_menus(&conn)?;
        let member_guild_constant = load_member_guild_constant(&conn)?;
        let member_guild_period = load_member_guild_period(&conn)?;
        let member_guild_cheer_rewards = load_reward_group(
            &conn,
            "m_member_guild_reward_lot",
            "member_master_id",
        )?;
        let daily_theater_client_ids = load_daily_theater_client_ids(&conn)?;
        let subscription_continue_rewards = load_subscription_continue_rewards(&conn)?;
        let member_login_bonus_birthdays = load_member_login_bonus_birthdays(&conn, &suits)?;

        let drop_content_rows: usize = live_drop_contents.values().map(Vec::len).sum();
        timer.finish(format!(
            "cards={} members={} lives={} diffs={} missions={} trees={} drop_rows={}",
            cards.len(),
            members.len(),
            lives.len(),
            live_difficulties.len(),
            missions.len(),
            training_trees.len(),
            drop_content_rows
        ));

        Ok(Self {
            region: region.to_string(),
            constant_int,
            user_ranks,
            user_rank_max,
            activity_point_recovery_prices,
            card_rarities,
            card_levels,
            cards,
            cards_by_member,
            members,
            members_by_birthday,
            member_love_levels,
            member_love_panels,
            member_love_panel_cells,
            suits,
            emblems,
            navi_voices,
            custom_backgrounds,
            lives,
            live_member_mappings,
            live_dailies,
            live_daily_difficulties,
            live_party_names,
            live_difficulties,
            live_drop_groups,
            live_drop_contents,
            content_type_is_unique,
            training_tree_item_sets,
            training_tree_designs,
            training_tree_cell_contents,
            training_tree_mappings,
            training_trees,
            accessories,
            accessory_melt_groups,
            accessory_rarity_up_groups,
            accessory_level_up_items,
            missions,
            missions_by_condition,
            missions_by_term,
            beginner_challenges,
            beginner_challenge_cells,
            story_main_cells,
            story_members,
            story_event_details,
            story_event_banners,
            story_event_stories_by_event,
            event_marathon_bonus_cards,
            event_marathon_bonus_members,
            event_mining_bonus_cards,
            exchange_event_point_icons,
            towers,
            tower_clear_rewards,
            tower_progress_rewards,
            lesson_menus,
            member_guild_constant,
            member_guild_period,
            member_guild_cheer_rewards,
            daily_theater_client_ids,
            subscription_continue_rewards,
            member_login_bonus_birthdays,
        })
    }

    pub fn get_live_party_info(&self, c1: i32, c2: i32, c3: i32) -> (i32, &str) {
        let mut roles = [
            self.cards.get(&c1).map(|c| c.role).unwrap_or(1),
            self.cards.get(&c2).map(|c| c.role).unwrap_or(1),
            self.cards.get(&c3).map(|c| c.role).unwrap_or(1),
        ];
        roles.sort_unstable();
        for p in &self.live_party_names {
            let mut pr = [p.role_1, p.role_2, p.role_3];
            pr.sort_unstable();
            if pr == roles {
                return (p.live_party_icon, &p.name_key);
            }
        }
        self.live_party_names
            .first()
            .map(|p| (p.live_party_icon, p.name_key.as_str()))
            .unwrap_or((1, ""))
    }

    pub fn is_unique_content_type(&self, content_type: i32) -> bool {
        if let Some(&is_unique) = self.content_type_is_unique.get(&content_type) {
            return is_unique;
        }
        matches!(
            content_type,
            idolfestive_core::enums::CONTENT_TYPE_SUIT
                | idolfestive_core::enums::CONTENT_TYPE_VOICE
                | idolfestive_core::enums::CONTENT_TYPE_EMBLEM
                | idolfestive_core::enums::CONTENT_TYPE_STORY_SIDE
                | idolfestive_core::enums::CONTENT_TYPE_STORY_MEMBER
                | idolfestive_core::enums::CONTENT_TYPE_CUSTOM_BACKGROUND
        )
    }

    /// Returns the highest `story_main_cell.id` belonging to `chapter_id` (used for chapter-clear checks).
    pub fn last_cell_for_story_chapter(&self, chapter_id: i32) -> Option<i32> {
        self.story_main_cells
            .values()
            .filter(|c| c.chapter_id == chapter_id)
            .map(|c| c.id)
            .max()
    }

    /// Resolves a `m_live_drop_group.group_id` (matching `drop_color`, falling back to any color in
    /// the group) to its candidate `ContentRow` items, or falls back directly to `m_live_drop_content`.
    pub fn resolve_live_drop_pool(&self, group_id: i32, drop_color: i32) -> Vec<ContentRow> {
        let mut out = Vec::new();
        if let Some(group) = self.live_drop_groups.get(&group_id) {
            let matching_color: Vec<&LiveDropGroupEntry> = group
                .entries
                .iter()
                .filter(|e| e.drop_count > 0 && e.drop_color == drop_color)
                .collect();
            let chosen: Vec<&LiveDropGroupEntry> = if !matching_color.is_empty() {
                matching_color
            } else {
                group.entries.iter().filter(|e| e.drop_count > 0).collect()
            };
            for entry in chosen {
                if let Some(rows) = self.live_drop_contents.get(&entry.drop_content_group_id) {
                    out.extend_from_slice(rows);
                }
            }
        }
        if out.is_empty()
            && let Some(rows) = self.live_drop_contents.get(&group_id)
        {
            out.extend_from_slice(rows);
        }
        out
    }
}

fn load_daily_theater_client_ids(conn: &Connection) -> Result<HashMap<String, HashSet<i32>>> {
    let mut out: HashMap<String, HashSet<i32>> = HashMap::new();
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='m_daily_theater_archive_client')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if !exists {
        return Ok(out);
    }
    let mut stmt = conn.prepare(
        "SELECT lang, daily_theater_id FROM m_daily_theater_archive_client",
    )?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?)))? {
        let (lang, id) = row?;
        out.entry(lang).or_default().insert(id);
    }
    Ok(out)
}

fn load_constant_int(conn: &Connection) -> Result<HashMap<i32, i32>> {
    let mut stmt = conn.prepare("SELECT constant_int, value FROM m_constant_int")?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
        let (k, v) = row?;
        map.insert(k, v);
    }
    Ok(map)
}

fn load_user_ranks(conn: &Connection) -> Result<(HashMap<i32, UserRankData>, i32)> {
    let mut stmt = conn.prepare(
        "SELECT rank, exp, max_lp, max_ap, friend_limit, additional_accessory_limit FROM m_user_rank",
    )?;
    let mut map = HashMap::new();
    let mut max_rank = 1;
    for row in stmt.query_map([], |r| {
        Ok(UserRankData {
            rank: r.get(0)?,
            exp: r.get(1)?,
            max_lp: r.get(2)?,
            max_ap: r.get(3)?,
            friend_limit: r.get(4)?,
            additional_accessory_limit: r.get(5)?,
        })
    })? {
        let item = row?;
        if item.rank > max_rank {
            max_rank = item.rank;
        }
        map.insert(item.rank, item);
    }
    Ok((map, max_rank))
}

fn load_ap_recovery_prices(conn: &Connection) -> Result<Vec<(i32, i32)>> {
    let mut stmt = conn.prepare(
        "SELECT recovery_count, amount FROM m_activity_point_recovery_price ORDER BY recovery_count",
    )?;
    let mut out = Vec::new();
    for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
        out.push(row?);
    }
    Ok(out)
}

fn load_card_rarities(conn: &Connection) -> Result<HashMap<i32, CardRarityData>> {
    let mut stmt =
        conn.prepare("SELECT card_rarity_type, max_level, plus_level FROM m_card_rarity")?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(CardRarityData {
            card_rarity_type: r.get(0)?,
            max_level: r.get(1)?,
            plus_level: r.get(2)?,
        })
    })? {
        let item = row?;
        map.insert(item.card_rarity_type, item);
    }
    Ok(map)
}

fn load_card_levels(conn: &Connection) -> Result<HashMap<i32, Vec<CardLevelEntry>>> {
    let mut stmt = conn.prepare(
        "SELECT card_rarity_type, level, exp, game_money FROM m_card_level ORDER BY card_rarity_type, level",
    )?;
    let mut map: HashMap<i32, Vec<CardLevelEntry>> = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            CardLevelEntry {
                level: r.get(1)?,
                exp: r.get(2)?,
                game_money: r.get(3)?,
            },
        ))
    })? {
        let (rarity, entry) = row?;
        map.entry(rarity).or_default().push(entry);
    }
    Ok(map)
}

fn load_cards(conn: &Connection) -> Result<(HashMap<i32, CardData>, HashMap<i32, Vec<i32>>)> {
    let mut grade_map: HashMap<i32, HashMap<i32, Vec<ContentRow>>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT card_id, grade, content_type, content_id, content_amount FROM m_card_grade_up_item",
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
            let (card_id, grade, content) = row?;
            grade_map
                .entry(card_id)
                .or_default()
                .entry(grade)
                .or_default()
                .push(content);
        }
    }

    let mut appearances: HashMap<i32, (String, String, String, String)> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT card_m_id, appearance_type, card_name, image_asset_path FROM m_card_appearance",
    ) {
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                r.get::<_, i32>(1)?,
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            ))
        })? {
            let (cid, app_type, cname, img) = row?;
            let entry = appearances.entry(cid).or_default();
            if app_type == 1 {
                entry.0 = cname;
                entry.2 = img;
            } else if app_type == 2 {
                entry.1 = cname;
                entry.3 = img;
            }
        }
    }

    let mut stmt = conn.prepare(
        "SELECT id, member_m_id, card_rarity_type, card_attribute, role, training_tree_m_id, \
         passive_skill_slot, max_passive_skill_slot FROM m_card",
    )?;
    let mut cards = HashMap::new();
    let mut by_member: HashMap<i32, Vec<i32>> = HashMap::new();
    for row in stmt.query_map([], |r| {
        let id: i32 = r.get(0)?;
        let member_m_id: i32 = r.get(1)?;
        Ok(CardData {
            id,
            member_m_id,
            card_rarity_type: r.get(2)?,
            card_attribute: r.get(3)?,
            role: r.get(4)?,
            training_tree_m_id: r.get(5)?,
            passive_skill_slot: r.get(6)?,
            max_passive_skill_slot: r.get(7)?,
            normal_name_key: String::new(),
            awakened_name_key: String::new(),
            normal_image_asset_path: String::new(),
            awakened_image_asset_path: String::new(),
            grade_up_items: HashMap::new(),
        })
    })? {
        let mut card = row?;
        if let Some((n_name, a_name, n_img, a_img)) = appearances.remove(&card.id) {
            card.normal_name_key = n_name;
            card.awakened_name_key = a_name;
            card.normal_image_asset_path = n_img;
            card.awakened_image_asset_path = a_img;
        }
        if let Some(g) = grade_map.remove(&card.id) {
            card.grade_up_items = g;
        }
        by_member.entry(card.member_m_id).or_default().push(card.id);
        cards.insert(card.id, card);
    }
    Ok((cards, by_member))
}

fn load_member_love_levels(conn: &Connection) -> Result<Vec<i32>> {
    let mut stmt = conn.prepare("SELECT love_level, love_point FROM m_member_love_level ORDER BY love_level")?;
    let mut points = vec![0i32];
    for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
        let (lvl, pt) = row?;
        if lvl as usize >= points.len() {
            points.resize(lvl as usize + 1, 0);
        }
        points[lvl as usize] = pt;
    }
    Ok(points)
}

fn load_members(conn: &Connection) -> Result<(HashMap<i32, MemberData>, HashMap<i32, Vec<i32>>)> {
    let mut inits = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT member_m_id, suit_m_id, custom_background_m_id, love_level, love_point, love_point_limit \
             FROM m_member_init",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                MemberInitData {
                    suit_m_id: r.get(1)?,
                    custom_background_m_id: r.get(2)?,
                    love_level: r.get(3)?,
                    love_point: r.get(4)?,
                    love_point_limit: r.get(5)?,
                },
            ))
        })? {
            let (id, init) = row?;
            inits.insert(id, init);
        }
    }

    let mut units = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT member_m_id, member_unit FROM m_member_unit_detail")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
            let (id, unit) = row?;
            units.insert(id, unit);
        }
    }

    let mut rewards_by_member: HashMap<i32, HashMap<i32, Vec<ContentRow>>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT member_m_id, love_level, content_type, content_id, content_amount \
             FROM m_member_love_level_reward",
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
            let (mid, lvl, content) = row?;
            rewards_by_member
                .entry(mid)
                .or_default()
                .entry(lvl)
                .or_default()
                .push(content);
        }
    }

    let mut stmt = conn.prepare(
        "SELECT id, member_group, school_grade, name, birth_month, birth_day FROM m_member",
    )?;
    let mut members = HashMap::new();
    let mut by_bday: HashMap<i32, Vec<i32>> = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            r.get::<_, i32>(1)?,
            r.get::<_, i32>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i32>(4)?,
            r.get::<_, i32>(5)?,
        ))
    })? {
        let (id, member_group, school_grade, name_key, birth_month, birth_day) = row?;
        let init = inits.remove(&id).unwrap_or(MemberInitData {
            suit_m_id: 0,
            custom_background_m_id: 0,
            love_level: 1,
            love_point: 0,
            love_point_limit: 0,
        });
        by_bday.entry(birth_month * 100 + birth_day).or_default().push(id);
        members.insert(
            id,
            MemberData {
                id,
                member_group,
                school_grade,
                name_key,
                birth_month,
                birth_day,
                member_unit: units.get(&id).copied().unwrap_or(0),
                init,
                love_level_rewards: rewards_by_member.remove(&id).unwrap_or_default(),
            },
        );
    }
    Ok((members, by_bday))
}

fn load_member_love_panels(conn: &Connection) -> Result<HashMap<i32, MemberLovePanelData>> {
    let mut bonuses_map: HashMap<i32, Vec<MemberLovePanelBonus>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT member_love_panel_master_id, bonus_type, bonus_value FROM m_member_love_panel_bonus",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                MemberLovePanelBonus {
                    bonus_type: r.get(1)?,
                    bonus_value: r.get(2)?,
                },
            ))
        })? {
            let (pid, b) = row?;
            bonuses_map.entry(pid).or_default().push(b);
        }
    }

    let mut stmt = conn.prepare(
        "SELECT id, love_level_master_love_level, member_master_id \
         FROM m_member_love_panel ORDER BY member_master_id, love_level_master_love_level",
    )?;
    let mut ordered = Vec::new();
    for row in stmt.query_map([], |r| {
        Ok(MemberLovePanelData {
            id: r.get(0)?,
            love_level_master_love_level: r.get(1)?,
            member_master_id: r.get(2)?,
            next_panel_id: None,
            bonuses: Vec::new(),
        })
    })? {
        ordered.push(row?);
    }

    for i in 0..ordered.len().saturating_sub(1) {
        if ordered[i].member_master_id == ordered[i + 1].member_master_id {
            ordered[i].next_panel_id = Some(ordered[i + 1].id);
        }
    }

    let mut map = HashMap::with_capacity(ordered.len());
    for mut p in ordered {
        if let Some(b) = bonuses_map.remove(&p.id) {
            p.bonuses = b;
        }
        map.insert(p.id, p);
    }
    Ok(map)
}

fn load_member_love_panel_cells(
    conn: &Connection,
) -> Result<HashMap<i32, MemberLovePanelCellData>> {
    let mut sources: HashMap<i32, Vec<ContentRow>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT member_love_panel_cell_master_id, content_type, content_id, content_amount \
             FROM m_member_love_panel_cell_source_content ORDER BY display_order",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                ContentRow {
                    content_type: r.get(1)?,
                    content_id: r.get(2)?,
                    content_amount: r.get(3)?,
                },
            ))
        })? {
            let (cid, c) = row?;
            sources.entry(cid).or_default().push(c);
        }
    }

    let mut stmt = conn.prepare(
        "SELECT id, panel_index, member_love_panel_master_id, bonus_type, bonus_value \
         FROM m_member_love_panel_cell",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(MemberLovePanelCellData {
            id: r.get(0)?,
            panel_index: r.get(1)?,
            member_love_panel_master_id: r.get(2)?,
            bonus_type: r.get(3)?,
            bonus_value: r.get(4)?,
            source_contents: Vec::new(),
        })
    })? {
        let mut cell = row?;
        if let Some(src) = sources.remove(&cell.id) {
            cell.source_contents = src;
        }
        map.insert(cell.id, cell);
    }
    Ok(map)
}

fn load_suits(conn: &Connection) -> Result<HashMap<i32, SuitData>> {
    let mut stmt = conn.prepare(
        "SELECT id, member_m_id, name, suit_release_route, suit_release_value FROM m_suit",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(SuitData {
            id: r.get(0)?,
            member_m_id: r.get(1)?,
            name_key: r.get(2)?,
            suit_release_route: r.get(3)?,
            suit_release_value: r.get(4)?,
        })
    })? {
        let s = row?;
        map.insert(s.id, s);
    }
    Ok(map)
}

fn load_emblems(conn: &Connection) -> Result<HashMap<i32, EmblemData>> {
    let mut stmt = conn.prepare(
        "SELECT id, grade, emblem_type, emblem_clear_condition_type, emblem_clear_condition_param FROM m_emblem",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(EmblemData {
            id: r.get(0)?,
            grade: r.get::<_, Option<i32>>(1)?.unwrap_or(0),
            emblem_type: r.get(2)?,
            clear_condition_type: r.get(3)?,
            clear_condition_param: r.get::<_, Option<i32>>(4)?.unwrap_or(0),
        })
    })? {
        let e = row?;
        map.insert(e.id, e);
    }
    Ok(map)
}

fn load_navi_voices(conn: &Connection) -> Result<HashMap<i32, NaviVoiceData>> {
    let mut stmt = conn.prepare(
        "SELECT id, member_m_id, navi_voice_release_route, navi_voice_release_value FROM m_navi_voice",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(NaviVoiceData {
            id: r.get(0)?,
            member_m_id: r.get(1)?,
            release_route: r.get(2)?,
            release_value: r.get(3)?,
        })
    })? {
        let v = row?;
        map.insert(v.id, v);
    }
    Ok(map)
}

fn load_custom_backgrounds(conn: &Connection) -> Result<HashMap<i32, CustomBackgroundData>> {
    let mut stmt = conn.prepare(
        "SELECT id, background_id, release_route, release_value FROM m_custom_background",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(CustomBackgroundData {
            id: r.get(0)?,
            background_id: r.get(1)?,
            release_route: r.get(2)?,
            release_value: r.get(3)?,
        })
    })? {
        let b = row?;
        map.insert(b.id, b);
    }
    Ok(map)
}

fn load_lives_and_difficulties(
    conn: &Connection,
) -> Result<(HashMap<i32, LiveData>, HashMap<i32, LiveDifficultyData>)> {
    let mut lives = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT live_id, is_2d_live, live_member_mapping_id, name, member_group, member_unit FROM m_live",
        )?;
        for row in stmt.query_map([], |r| {
            Ok(LiveData {
                live_id: r.get(0)?,
                is_2d_live: r.get::<_, i32>(1)? != 0,
                live_member_mapping_id: r.get(2)?,
                name_key: r.get(3)?,
                member_group: r.get(4)?,
                member_unit: r.get(5)?,
                difficulty_ids: Vec::new(),
            })
        })? {
            let l = row?;
            lives.insert(l.live_id, l);
        }
    }

    let mut missions_map: HashMap<i32, Vec<LiveDifficultyMission>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT live_difficulty_master_id, position, target_type, target_value, \
             content_type, content_id, content_amount \
             FROM m_live_difficulty_mission ORDER BY position",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                LiveDifficultyMission {
                    position: r.get(1)?,
                    target_type: r.get(2)?,
                    target_value: r.get(3)?,
                    reward: ContentRow {
                        content_type: r.get(4)?,
                        content_id: r.get(5)?,
                        content_amount: r.get(6)?,
                    },
                },
            ))
        })? {
            let (ld_id, m) = row?;
            missions_map.entry(ld_id).or_default().push(m);
        }
    }

    let mut gimmicks_map: HashMap<i32, Vec<LiveDifficultyGimmick>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, live_difficulty_master_id, trigger_type, condition_master_id1, \
             condition_master_id2, skill_master_id FROM m_live_difficulty_gimmick",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(1)?,
                LiveDifficultyGimmick {
                    id: r.get(0)?,
                    trigger_type: r.get(2)?,
                    condition_master_id1: r.get(3)?,
                    condition_master_id2: r.get(4)?,
                    skill_master_id: r.get(5)?,
                },
            ))
        })? {
            let (ld_id, g) = row?;
            gimmicks_map.entry(ld_id).or_default().push(g);
        }
    }

    let mut note_gimmicks_map: HashMap<i32, Vec<LiveDifficultyNoteGimmick>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT live_difficulty_id, note_id, note_gimmick_type, note_gimmick_icon_type, \
             skill_master_id FROM m_live_difficulty_note_gimmick",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                LiveDifficultyNoteGimmick {
                    note_id: r.get(1)?,
                    note_gimmick_type: r.get(2)?,
                    note_gimmick_icon_type: r.get(3)?,
                    skill_master_id: r.get(4)?,
                },
            ))
        })? {
            let (ld_id, ng) = row?;
            note_gimmicks_map.entry(ld_id).or_default().push(ng);
        }
    }

    let mut diffs = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT live_difficulty_id, live_id, live_difficulty_type, unlock_pattern, \
             target_voltage, note_emit_msec, consumed_lp, reward_user_exp, note_drop_group_id, \
             drop_choose_count, rare_drop_rate, drop_content_group_id, rare_drop_content_group_id, \
             additional_drop_max_count, additional_drop_content_group_id, \
             additional_rare_drop_content_group_id, bottom_technique, additional_drop_decay_technique, \
             reward_base_love_point, evaluation_s_score, evaluation_a_score, evaluation_b_score, \
             evaluation_c_score, lose_at_death, skip_master_id, is_count_target \
             FROM m_live_difficulty",
        )?;
        for row in stmt.query_map([], |r| {
            let id: i32 = r.get(0)?;
            Ok(LiveDifficultyData {
                live_difficulty_id: id,
                live_id: r.get(1)?,
                live_difficulty_type: r.get(2)?,
                unlock_pattern: r.get(3)?,
                target_voltage: r.get(4)?,
                note_emit_msec: r.get(5)?,
                consumed_lp: r.get(6)?,
                reward_user_exp: r.get(7)?,
                note_drop_group_id: r.get(8)?,
                drop_choose_count: r.get(9)?,
                rare_drop_rate: r.get(10)?,
                drop_content_group_id: r.get(11)?,
                rare_drop_content_group_id: r.get(12)?,
                additional_drop_max_count: r.get(13)?,
                additional_drop_content_group_id: r.get(14)?,
                additional_rare_drop_content_group_id: r.get(15)?,
                bottom_technique: r.get(16)?,
                additional_drop_decay_technique: r.get(17)?,
                reward_base_love_point: r.get(18)?,
                evaluation_s_score: r.get(19)?,
                evaluation_a_score: r.get(20)?,
                evaluation_b_score: r.get(21)?,
                evaluation_c_score: r.get(22)?,
                lose_at_death: r.get::<_, i32>(23)? != 0,
                skip_master_id: r.get(24)?,
                is_count_target: r.get::<_, i32>(25)? != 0,
                missions: Vec::new(),
                gimmicks: Vec::new(),
                note_gimmicks: Vec::new(),
            })
        })? {
            let mut ld = row?;
            if let Some(m) = missions_map.remove(&ld.live_difficulty_id) {
                ld.missions = m;
            }
            if let Some(g) = gimmicks_map.remove(&ld.live_difficulty_id) {
                ld.gimmicks = g;
            }
            if let Some(ng) = note_gimmicks_map.remove(&ld.live_difficulty_id) {
                ld.note_gimmicks = ng;
            }
            diffs.insert(ld.live_difficulty_id, ld);
        }
    }
    Ok((lives, diffs))
}

fn load_live_member_mappings(
    conn: &Connection,
) -> Result<HashMap<i32, Vec<LiveMemberMappingEntry>>> {
    let mut map: HashMap<i32, Vec<LiveMemberMappingEntry>> = HashMap::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT mapping_id, position, member_master_id, is_center \
         FROM m_live_member_mapping ORDER BY mapping_id, position",
    ) else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            LiveMemberMappingEntry {
                position: r.get(1)?,
                member_master_id: r.get(2)?,
                is_center: r.get::<_, i32>(3)? != 0,
            },
        ))
    })? {
        let (mid, entry) = row?;
        map.entry(mid).or_default().push(entry);
    }
    Ok(map)
}

fn load_live_daily_difficulties(conn: &Connection) -> Result<HashMap<(i32, i32), (i32, i32)>> {
    let mut map = HashMap::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT live_daily_id, live_difficulty_id, drop_content_group_id, rare_drop_content_group_id \
         FROM m_live_daily_difficulty",
    ) else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| {
        Ok((
            (r.get::<_, i32>(0)?, r.get::<_, i32>(1)?),
            (r.get::<_, i32>(2)?, r.get::<_, i32>(3)?),
        ))
    })? {
        let (key, val) = row?;
        map.insert(key, val);
    }
    Ok(map)
}

fn load_content_type_settings(conn: &Connection) -> Result<HashMap<i32, bool>> {
    let mut map = HashMap::new();
    let Ok(mut stmt) = conn.prepare("SELECT id, is_unique FROM m_content_setting") else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)? != 0)))? {
        let (id, is_unique) = row?;
        map.insert(id, is_unique);
    }
    Ok(map)
}

fn load_live_dailies(conn: &Connection) -> Result<HashMap<i32, LiveDailyData>> {
    let mut stmt = conn.prepare(
        "SELECT id, live_id, limit_count, max_limit_count_recover, weekday, start_at, end_at FROM m_live_daily",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(LiveDailyData {
            id: r.get(0)?,
            live_id: r.get(1)?,
            limit_count: r.get(2)?,
            max_limit_count_recover: r.get(3)?,
            weekday: r.get::<_, Option<i32>>(4)?.unwrap_or(0),
            start_at: r.get(5)?,
            end_at: r.get::<_, Option<i64>>(6)?.unwrap_or(i64::MAX),
        })
    })? {
        let d = row?;
        map.insert(d.id, d);
    }
    Ok(map)
}

fn load_live_party_names(conn: &Connection) -> Result<Vec<LivePartyNameData>> {
    let mut stmt = conn.prepare(
        "SELECT id, role_1, role_2, role_3, name, live_party_icon FROM m_live_party_name",
    )?;
    let mut out = Vec::new();
    for row in stmt.query_map([], |r| {
        Ok(LivePartyNameData {
            id: r.get(0)?,
            role_1: r.get(1)?,
            role_2: r.get(2)?,
            role_3: r.get(3)?,
            name_key: r.get(4)?,
            live_party_icon: r.get(5)?,
        })
    })? {
        out.push(row?);
    }
    Ok(out)
}

fn load_live_drop_groups(conn: &Connection) -> Result<HashMap<i32, LiveDropGroupData>> {
    let mut stmt = conn.prepare(
        "SELECT group_id, drop_color, drop_count, drop_content_group_id FROM m_live_drop_group",
    )?;
    let mut map: HashMap<i32, LiveDropGroupData> = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            LiveDropGroupEntry {
                drop_color: r.get(1)?,
                drop_count: r.get(2)?,
                drop_content_group_id: r.get(3)?,
            },
        ))
    })? {
        let (gid, entry) = row?;
        map.entry(gid)
            .or_insert_with(|| LiveDropGroupData {
                group_id: gid,
                entries: Vec::new(),
            })
            .entries
            .push(entry);
    }
    Ok(map)
}

fn load_live_drop_contents(conn: &Connection) -> Result<HashMap<i32, Vec<ContentRow>>> {
    let mut stmt = conn.prepare(
        "SELECT drop_content_group_id, content_type, content_id, amount FROM m_live_drop_content",
    )?;
    let mut map: HashMap<i32, Vec<ContentRow>> = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            ContentRow {
                content_type: r.get(1)?,
                content_id: r.get(2)?,
                content_amount: r.get(3)?,
            },
        ))
    })? {
        let (gid, content) = row?;
        map.entry(gid).or_default().push(content);
    }
    Ok(map)
}

fn load_training_tree_item_sets(conn: &Connection) -> Result<HashMap<i32, Vec<ContentRow>>> {
    load_content_group_table(conn, "m_training_tree_cell_item_set")
}

fn load_content_group_table(conn: &Connection, table: &str) -> Result<HashMap<i32, Vec<ContentRow>>> {
    let sql = format!(
        "SELECT id, content_type, content_id, content_amount FROM {}",
        table
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut map: HashMap<i32, Vec<ContentRow>> = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            ContentRow {
                content_type: r.get(1)?,
                content_id: r.get(2)?,
                content_amount: r.get(3)?,
            },
        ))
    })? {
        let (id, c) = row?;
        map.entry(id).or_default().push(c);
    }
    Ok(map)
}

fn load_reward_group(
    conn: &Connection,
    table: &str,
    group_col: &str,
) -> Result<HashMap<i32, Vec<ContentRow>>> {
    let sql = format!(
        "SELECT {}, content_type, content_id, content_amount FROM {} ORDER BY display_order",
        group_col, table
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut map: HashMap<i32, Vec<ContentRow>> = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            ContentRow {
                content_type: r.get(1)?,
                content_id: r.get(2)?,
                content_amount: r.get(3)?,
            },
        ))
    })? {
        let (id, c) = row?;
        map.entry(id).or_default().push(c);
    }
    Ok(map)
}

fn load_training_tree_designs(
    conn: &Connection,
) -> Result<HashMap<i32, Vec<TrainingTreeDesignNode>>> {
    let mut stmt = conn.prepare(
        "SELECT id, cell_id, parent_cell_id, parent_branch_type FROM m_training_tree_design",
    )?;
    let mut map: HashMap<i32, Vec<TrainingTreeDesignNode>> = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            TrainingTreeDesignNode {
                cell_id: r.get(1)?,
                parent_cell_id: r.get(2)?,
                parent_branch_type: r.get(3)?,
            },
        ))
    })? {
        let (id, node) = row?;
        map.entry(id).or_default().push(node);
    }
    Ok(map)
}

fn load_training_tree_cell_contents(
    conn: &Connection,
) -> Result<HashMap<i32, Vec<TrainingTreeCellContentData>>> {
    let mut stmt = conn.prepare(
        "SELECT id, cell_id, training_tree_cell_type, training_content_no, required_grade, \
         training_tree_cell_item_set_m_id, sns_coin FROM m_training_tree_cell_content",
    )?;
    let mut map: HashMap<i32, Vec<TrainingTreeCellContentData>> = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(TrainingTreeCellContentData {
            id: r.get(0)?,
            cell_id: r.get(1)?,
            training_tree_cell_type: r.get(2)?,
            training_content_no: r.get(3)?,
            required_grade: r.get(4)?,
            item_set_m_id: r.get(5)?,
            sns_coin: r.get(6)?,
        })
    })? {
        let c = row?;
        map.entry(c.id).or_default().push(c);
    }
    Ok(map)
}

fn load_training_tree_mappings(conn: &Connection) -> Result<HashMap<i32, TrainingTreeMappingData>> {
    let mut stmt = conn.prepare(
        "SELECT id, training_tree_cell_content_m_id, training_tree_design_m_id FROM m_training_tree_mapping",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(TrainingTreeMappingData {
            id: r.get(0)?,
            cell_content_m_id: r.get(1)?,
            design_m_id: r.get(2)?,
        })
    })? {
        let m = row?;
        map.insert(m.id, m);
    }
    Ok(map)
}

fn load_training_trees(conn: &Connection) -> Result<HashMap<i32, TrainingTreeData>> {
    let mut params_map: HashMap<i32, Vec<TrainingTreeCardParam>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, training_content_no, training_content_type, value \
             FROM m_training_tree_card_param ORDER BY training_content_no",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                TrainingTreeCardParam {
                    training_content_no: r.get(1)?,
                    training_content_type: r.get(2)?,
                    value: r.get(3)?,
                },
            ))
        })? {
            let (id, p) = row?;
            params_map.entry(id).or_default().push(p);
        }
    }

    let mut story_sides: HashMap<i32, HashMap<i32, i32>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT card_m_id, training_content_type, story_side_m_id FROM m_training_tree_card_story_side",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?, r.get::<_, i32>(2)?))
        })? {
            let (cid, ctype, sid) = row?;
            story_sides.entry(cid).or_default().insert(ctype, sid);
        }
    }

    let mut suits_map: HashMap<i32, Vec<i32>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT card_m_id, suit_m_id FROM m_training_tree_card_suit ORDER BY training_content_no",
        )?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
            let (cid, sid) = row?;
            suits_map.entry(cid).or_default().push(sid);
        }
    }

    let mut voices_map: HashMap<i32, Vec<i32>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT card_m_id, navi_action_id FROM m_training_tree_card_voice ORDER BY training_content_no",
        )?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
            let (cid, vid) = row?;
            voices_map.entry(cid).or_default().push(vid);
        }
    }

    let mut progress_map: HashMap<i32, Vec<TrainingTreeProgressReward>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT card_master_id, activate_num, content_type, content_id, content_amount \
             FROM m_training_tree_progress_reward ORDER BY activate_num",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                TrainingTreeProgressReward {
                    activate_num: r.get(1)?,
                    reward: ContentRow {
                        content_type: r.get(2)?,
                        content_id: r.get(3)?,
                        content_amount: r.get(4)?,
                    },
                },
            ))
        })? {
            let (cid, pr) = row?;
            progress_map.entry(cid).or_default().push(pr);
        }
    }

    let mut stmt = conn.prepare(
        "SELECT id, training_tree_mapping_m_id, training_tree_card_param_m_id FROM m_training_tree",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?, r.get::<_, i32>(2)?))
    })? {
        let (id, mapping_m_id, card_param_m_id) = row?;
        map.insert(
            id,
            TrainingTreeData {
                id,
                mapping_m_id,
                card_param_m_id,
                params: params_map.remove(&card_param_m_id).unwrap_or_default(),
                story_sides: story_sides.remove(&id).unwrap_or_default(),
                suit_m_ids: suits_map.remove(&id).unwrap_or_default(),
                voice_ids: voices_map.remove(&id).unwrap_or_default(),
                progress_rewards: progress_map.remove(&id).unwrap_or_default(),
            },
        );
    }
    Ok(map)
}

fn load_accessory_level_up_items(conn: &Connection) -> Result<HashMap<i32, (i32, i32, i32, i32)>> {
    let mut stmt = conn.prepare(
        "SELECT id, rarity, attribute, plus_exp, game_money FROM m_accessory_level_up_item",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            (
                r.get::<_, i32>(1)?,
                r.get::<_, i32>(2)?,
                r.get::<_, i32>(3)?,
                r.get::<_, i32>(4)?,
            ),
        ))
    })? {
        let (id, info) = row?;
        map.insert(id, info);
    }
    Ok(map)
}

fn load_accessories(conn: &Connection) -> Result<HashMap<i32, AccessoryData>> {
    let mut grades_map: HashMap<i32, Vec<AccessoryGradeData>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT accessory_master_id, grade, max_level, accessory_passive_skill_1_master_id, \
             accessory_passive_skill_2_master_id FROM m_accessory_grade_up ORDER BY grade",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                AccessoryGradeData {
                    grade: r.get(1)?,
                    max_level: r.get(2)?,
                    passive_skill_1_master_id: r.get(3)?,
                    passive_skill_2_master_id: r.get(4)?,
                },
            ))
        })? {
            let (id, g) = row?;
            grades_map.entry(id).or_default().push(g);
        }
    }

    let mut level_exp_map: HashMap<i32, Vec<i32>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT accessory_master_id, exp FROM m_accessory_level_up ORDER BY level",
        )?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
            let (id, exp) = row?;
            level_exp_map.entry(id).or_insert_with(|| vec![0]).push(exp);
        }
    }

    let mut melt_map: HashMap<i32, Vec<i32>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT accessory_master_id, accessory_melt_group_master_id FROM m_accessory_melt ORDER BY grade",
        )?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
            let (id, mg) = row?;
            melt_map.entry(id).or_default().push(mg);
        }
    }

    let mut rarity_up_map: HashMap<i32, AccessoryRarityUpData> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT accessory_master_id, after_accessory_master_id, accessory_rarity_up_group_master_id \
             FROM m_accessory_rarity_up",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                AccessoryRarityUpData {
                    after_accessory_master_id: r.get(1)?,
                    rarity_up_group_master_id: r.get(2)?,
                },
            ))
        })? {
            let (id, ru) = row?;
            rarity_up_map.insert(id, ru);
        }
    }

    let mut stmt = conn.prepare(
        "SELECT id, rarity_type, attribute, role, max_grade FROM m_accessory",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            r.get::<_, i32>(1)?,
            r.get::<_, i32>(2)?,
            r.get::<_, i32>(3)?,
            r.get::<_, i32>(4)?,
        ))
    })? {
        let (id, rarity_type, attribute, role, max_grade) = row?;
        map.insert(
            id,
            AccessoryData {
                id,
                rarity_type,
                attribute,
                role,
                max_grade,
                grades: grades_map.remove(&id).unwrap_or_default(),
                level_exp: level_exp_map.remove(&id).unwrap_or_else(|| vec![0]),
                melt_group_ids: melt_map.remove(&id).unwrap_or_default(),
                rarity_up: rarity_up_map.remove(&id),
            },
        );
    }
    Ok(map)
}

fn load_missions(
    conn: &Connection,
) -> Result<(
    HashMap<i32, MissionData>,
    HashMap<i32, Vec<i32>>,
    HashMap<i32, Vec<i32>>,
)> {
    let mut rewards_map = load_reward_group(conn, "m_mission_reward", "mission_id")?;

    let mut stmt = conn.prepare(
        "SELECT id, term, trigger_type, trigger_condition_1, start_at, end_at, pickup_type, \
         mission_clear_condition_type, mission_clear_condition_count, \
         mission_clear_condition_param1, complete_mission_num FROM m_mission",
    )?;
    let mut missions = HashMap::new();
    let mut by_cond: HashMap<i32, Vec<i32>> = HashMap::new();
    let mut by_term: HashMap<i32, Vec<i32>> = HashMap::new();
    let mut child_links: Vec<(i32, i32)> = Vec::new();

    for row in stmt.query_map([], |r| {
        let id: i32 = r.get(0)?;
        let end_at_opt: Option<i64> = r.get(5)?;
        let end_at = match end_at_opt {
            Some(v) if v != 0 => v,
            _ => i64::MAX,
        };
        Ok(MissionData {
            id,
            term: r.get(1)?,
            trigger_type: r.get(2)?,
            trigger_condition_1: r.get::<_, Option<i32>>(3)?.unwrap_or(0),
            start_at: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
            end_at,
            pickup_type: r.get(6)?,
            clear_condition_type: r.get(7)?,
            clear_condition_count: r.get(8)?,
            clear_condition_param1: r.get(9)?,
            complete_mission_num: r.get(10)?,
            trigger_mission_ids: Vec::new(),
            rewards: Vec::new(),
        })
    })? {
        let mut m = row?;
        if let Some(rew) = rewards_map.remove(&m.id) {
            m.rewards = rew;
        }
        if m.trigger_type == idolfestive_core::enums::MISSION_TRIGGER_CLEAR_MISSION {
            child_links.push((m.trigger_condition_1, m.id));
        }
        by_cond.entry(m.clear_condition_type).or_default().push(m.id);
        by_term.entry(m.term).or_default().push(m.id);
        missions.insert(m.id, m);
    }

    for (parent_id, child_id) in child_links {
        if let Some(parent) = missions.get_mut(&parent_id) {
            parent.trigger_mission_ids.push(child_id);
        }
    }
    for v in by_cond.values_mut() {
        v.sort_unstable();
    }
    for v in by_term.values_mut() {
        v.sort_unstable();
    }
    Ok((missions, by_cond, by_term))
}

fn load_beginner_challenges(
    conn: &Connection,
) -> Result<(
    HashMap<i32, BeginnerChallengeData>,
    HashMap<i32, BeginnerChallengeCellData>,
)> {
    let mut complete_rewards: HashMap<i32, Vec<(i32, ContentRow)>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT challenge_m_id, complete_count, content_type, content_id, content_amount \
             FROM m_beginner_challenge_complete_reward",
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
            let (cid, cnt, content) = row?;
            complete_rewards.entry(cid).or_default().push((cnt, content));
        }
    }

    let mut challenges = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT id, cell_set_id FROM m_beginner_challenge")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
            let (id, cell_set_id) = row?;
            challenges.insert(
                id,
                BeginnerChallengeData {
                    id,
                    cell_set_id,
                    complete_rewards: complete_rewards.remove(&id).unwrap_or_default(),
                },
            );
        }
    }

    let mut cell_rewards = load_reward_group(conn, "m_challenge_reward", "cell_m_id")?;
    let mut cells = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, set_m_id, mission_clear_condition_type, mission_clear_condition_count, \
             mission_clear_condition_param1 FROM m_challenge_cell",
        )?;
        for row in stmt.query_map([], |r| {
            let id: i32 = r.get(0)?;
            Ok(BeginnerChallengeCellData {
                id,
                set_m_id: r.get(1)?,
                clear_condition_type: r.get(2)?,
                clear_condition_count: r.get(3)?,
                clear_condition_param1: r.get(4)?,
                rewards: Vec::new(),
            })
        })? {
            let mut c = row?;
            if let Some(rew) = cell_rewards.remove(&c.id) {
                c.rewards = rew;
            }
            cells.insert(c.id, c);
        }
    }

    Ok((challenges, cells))
}

fn load_story_main_cells(conn: &Connection) -> Result<HashMap<i32, StoryMainCellData>> {
    let mut stmt = conn.prepare(
        "SELECT id, part_id, chapter_id, type, live_difficulty_id, hard_live_difficulty_id, unlock_live_id \
         FROM m_story_main_cell",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(StoryMainCellData {
            id: r.get(0)?,
            part_id: r.get(1)?,
            chapter_id: r.get(2)?,
            cell_type: r.get(3)?,
            live_difficulty_id: r.get(4)?,
            hard_live_difficulty_id: r.get(5)?,
            unlock_live_id: r.get(6)?,
        })
    })? {
        let s = row?;
        map.insert(s.id, s);
    }
    Ok(map)
}

fn load_story_members(conn: &Connection) -> Result<HashMap<i32, StoryMemberData>> {
    let mut rewards = load_reward_group(conn, "m_story_member_rewards", "story_member_master_id")?;
    let mut stmt = conn.prepare(
        "SELECT id, member_m_id, story_no, love_level, unlock_live_id FROM m_story_member",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok(StoryMemberData {
            id: r.get(0)?,
            member_m_id: r.get(1)?,
            story_no: r.get(2)?,
            love_level: r.get(3)?,
            unlock_live_id: r.get(4)?,
            rewards: Vec::new(),
        })
    })? {
        let mut s = row?;
        if let Some(rew) = rewards.remove(&s.id) {
            s.rewards = rew;
        }
        map.insert(s.id, s);
    }
    Ok(map)
}

fn load_story_event_details(conn: &Connection) -> Result<HashMap<i32, (i32, i32, i32)>> {
    let mut stmt = conn.prepare(
        "SELECT story_event_id, story_unlock_item_id, amount, story_event_history_id \
         FROM m_story_event_history_detail",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            (r.get::<_, i32>(1)?, r.get::<_, i32>(2)?, r.get::<_, i32>(3)?),
        ))
    })? {
        let (id, info) = row?;
        map.insert(id, info);
    }
    Ok(map)
}

fn load_towers(conn: &Connection) -> Result<HashMap<i32, TowerData>> {
    let mut comp_map: HashMap<i32, Vec<TowerCompositionData>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT tower_id, floor_no, consume_performance, tower_cell_type, live_difficulty_id, \
             target_voltage, tower_clear_reward_id, tower_progress_reward_id \
             FROM m_tower_composition ORDER BY floor_no",
        )?;
        for row in stmt.query_map([], |r| {
            Ok(TowerCompositionData {
                tower_id: r.get(0)?,
                floor_no: r.get(1)?,
                consume_performance: r.get(2)?,
                tower_cell_type: r.get(3)?,
                live_difficulty_id: r.get(4)?,
                target_voltage: r.get(5)?,
                clear_reward_id: r.get(6)?,
                progress_reward_id: r.get(7)?,
            })
        })? {
            let c = row?;
            comp_map.entry(c.tower_id).or_default().push(c);
        }
    }

    let mut stmt = conn.prepare(
        "SELECT tower_id, card_use_limit, card_recovery_limit, free_recover_point_max_count, \
         recover_cost_by_sns_coin FROM m_tower",
    )?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            r.get::<_, i32>(1)?,
            r.get::<_, i32>(2)?,
            r.get::<_, i32>(3)?,
            r.get::<_, i32>(4)?,
        ))
    })? {
        let (tower_id, card_use_limit, card_recovery_limit, free_recover_point_max_count, recover_cost_by_sns_coin) = row?;
        map.insert(
            tower_id,
            TowerData {
                tower_id,
                card_use_limit,
                card_recovery_limit,
                free_recover_point_max_count,
                recover_cost_by_sns_coin,
                floors: comp_map.remove(&tower_id).unwrap_or_default(),
            },
        );
    }
    Ok(map)
}

fn load_lesson_menus(conn: &Connection) -> Result<HashMap<i32, LessonMenuData>> {
    let mut drops_map: HashMap<i32, Vec<(ContentRow, i32, i32)>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT lesson_menu_master_id, content_type, content_id, content_amount, weight, rarity \
             FROM m_lesson_drop_content ORDER BY display_order",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                r.get::<_, i32>(0)?,
                (
                    ContentRow {
                        content_type: r.get(1)?,
                        content_id: r.get(2)?,
                        content_amount: r.get(3)?,
                    },
                    r.get::<_, i32>(4)?,
                    r.get::<_, i32>(5)?,
                ),
            ))
        })? {
            let (mid, entry) = row?;
            drops_map.entry(mid).or_default().push(entry);
        }
    }

    let mut stmt = conn.prepare("SELECT id, passive_skill_drop_group_id FROM m_lesson_menu")?;
    let mut map = HashMap::new();
    for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))? {
        let (id, passive_skill_drop_group_id) = row?;
        map.insert(
            id,
            LessonMenuData {
                id,
                passive_skill_drop_group_id,
                drops: drops_map.remove(&id).unwrap_or_default(),
            },
        );
    }
    Ok(map)
}

fn load_member_guild_constant(conn: &Connection) -> Result<Option<MemberGuildConstantData>> {
    let mut stmt = conn.prepare(
        "SELECT start_at, love_point_calculation_num, voltage_calculation_num, \
         join_condition_point, join_condition_rank, daily_limit_point, support_point \
         FROM m_member_guild_constant LIMIT 1",
    )?;
    let mut rows = stmt.query_map([], |r| {
        Ok(MemberGuildConstantData {
            start_at: r.get(0)?,
            love_point_calculation_num: r.get(1)?,
            voltage_calculation_num: r.get(2)?,
            join_condition_point: r.get(3)?,
            join_condition_rank: r.get(4)?,
            daily_limit_point: r.get(5)?,
            support_point: r.get(6)?,
        })
    })?;
    Ok(rows.next().transpose()?)
}

fn load_member_guild_period(conn: &Connection) -> Result<Option<MemberGuildPeriodData>> {
    let mut stmt = conn.prepare(
        "SELECT id, start_at, end_at, transfer_start_secs, transfer_end_secs, \
         ranking_start_secs, ranking_end_secs, one_cycle_secs FROM m_member_guild_period LIMIT 1",
    )?;
    let mut rows = stmt.query_map([], |r| {
        Ok(MemberGuildPeriodData {
            id: r.get(0)?,
            start_at: r.get(1)?,
            end_at: r.get::<_, Option<i64>>(2)?.unwrap_or(i64::MAX),
            transfer_start_secs: r.get(3)?,
            transfer_end_secs: r.get(4)?,
            ranking_start_secs: r.get(5)?,
            ranking_end_secs: r.get(6)?,
            one_cycle_secs: r.get(7)?,
        })
    })?;
    Ok(rows.next().transpose()?)
}

fn load_story_event_banners(conn: &Connection) -> Result<HashMap<i32, String>> {
    let mut map = HashMap::new();
    let Ok(mut stmt) =
        conn.prepare("SELECT id, banner_image_asset_path FROM m_story_event_history")
    else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?)))? {
        let (id, path) = row?;
        map.insert(id, path);
    }
    Ok(map)
}

fn load_story_event_stories_by_event(
    conn: &Connection,
) -> Result<HashMap<i32, Vec<StoryEventDetailRow>>> {
    let mut map: HashMap<i32, Vec<StoryEventDetailRow>> = HashMap::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT story_event_id, event_master_id, story_number, title, description, \
         banner_thumbnail_path, detail_thumbnail_path, scenario_script_asset_path \
         FROM m_story_event_history_detail \
         ORDER BY event_master_id ASC, story_number DESC",
    ) else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| {
        Ok(StoryEventDetailRow {
            story_event_id: r.get(0)?,
            event_master_id: r.get(1)?,
            story_number: r.get(2)?,
            title_key: r.get(3)?,
            description_key: r.get(4)?,
            banner_thumbnail_path: r.get(5)?,
            detail_thumbnail_path: r.get(6)?,
            scenario_script_asset_path: r.get(7)?,
        })
    })? {
        let item = row?;
        map.entry(item.event_master_id).or_default().push(item);
    }
    Ok(map)
}

fn load_event_bonus_cards(
    conn: &Connection,
    table: &str,
    event_col: &str,
) -> Result<HashMap<i32, HashMap<i32, [i32; 6]>>> {
    let mut map: HashMap<i32, HashMap<i32, [i32; 6]>> = HashMap::new();
    let sql = format!(
        "SELECT {}, card_master_id, grade, value FROM {}",
        event_col, table
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            r.get::<_, i32>(1)?,
            r.get::<_, i32>(2)?,
            r.get::<_, i32>(3)?,
        ))
    })? {
        let (event_id, card_id, grade, val) = row?;
        if (0..6).contains(&grade) {
            map.entry(event_id)
                .or_default()
                .entry(card_id)
                .or_insert([0; 6])[grade as usize] = val;
        }
    }
    Ok(map)
}

fn load_event_marathon_bonus_members(conn: &Connection) -> Result<HashMap<i32, HashMap<i32, i32>>> {
    let mut map: HashMap<i32, HashMap<i32, i32>> = HashMap::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT event_marathon_master_id, member_master_id, value FROM m_event_marathon_bonus_member",
    ) else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            r.get::<_, i32>(1)?,
            r.get::<_, i32>(2)?,
        ))
    })? {
        let (event_id, member_id, val) = row?;
        map.entry(event_id).or_default().insert(member_id, val);
    }
    Ok(map)
}

fn load_exchange_event_point_icons(conn: &Connection) -> Result<HashMap<i32, String>> {
    let mut map = HashMap::new();
    let Ok(mut stmt) = conn.prepare("SELECT id, icon_asset_path FROM m_exchange_event_point")
    else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?)))? {
        let (id, icon) = row?;
        map.insert(id, icon);
    }
    Ok(map)
}

fn load_subscription_continue_rewards(conn: &Connection) -> Result<HashMap<i32, Vec<ContentRow>>> {
    let mut map: HashMap<i32, Vec<ContentRow>> = HashMap::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT r.continue_count, c.content_type, c.content_id, c.content_amount \
         FROM m_subscription_continue_reward r \
         JOIN m_subscription_continue_reward_content c ON c.reward_master_id = r.id \
         ORDER BY r.continue_count ASC, c.display_order ASC",
    ) else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i32>(0)?,
            ContentRow {
                content_type: r.get(1)?,
                content_id: r.get(2)?,
                content_amount: r.get(3)?,
            },
        ))
    })? {
        let (month, content) = row?;
        map.entry(month).or_default().push(content);
    }
    Ok(map)
}

fn load_member_login_bonus_birthdays(
    conn: &Connection,
    suits: &HashMap<i32, SuitData>,
) -> Result<HashMap<i32, Vec<MemberLoginBonusBirthdayData>>> {
    let mut map: HashMap<i32, Vec<MemberLoginBonusBirthdayData>> = HashMap::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, suit_master_id FROM m_login_bonus_birthday ORDER BY id DESC",
    ) else {
        return Ok(map);
    };
    for row in stmt.query_map([], |r| {
        Ok(MemberLoginBonusBirthdayData {
            id: r.get(0)?,
            suit_master_id: r.get(1)?,
        })
    })? {
        let entry = row?;
        if let Some(suit) = suits.get(&entry.suit_master_id) {
            map.entry(suit.member_m_id).or_default().push(entry);
        }
    }
    Ok(map)
}
