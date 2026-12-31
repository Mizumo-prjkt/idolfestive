use idolfestive_core::{KlabArray, KlabDict};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedText {
    pub dot_under_text: String,
}

impl LocalizedText {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            dot_under_text: text.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextureStruktur {
    pub v: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    pub content_type: i32,
    pub content_id: i32,
    pub content_amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserStatus {
    pub name: LocalizedText,
    pub nickname: LocalizedText,
    pub last_login_at: i64,
    pub rank: i32,
    pub exp: i32,
    pub message: LocalizedText,
    pub recommend_card_master_id: i32,
    pub max_friend_num: i32,
    pub live_point_full_at: i64,
    pub live_point_broken: i32,
    pub live_point_subscription_recovery_daily_count: i32,
    pub live_point_subscription_recovery_daily_reset_at: i64,
    pub activity_point_count: i32,
    pub activity_point_reset_at: i64,
    pub activity_point_payment_recovery_daily_count: i32,
    pub activity_point_payment_recovery_daily_reset_at: i64,
    pub game_money: i32,
    pub card_exp: i32,
    pub free_sns_coin: i32,
    pub apple_sns_coin: i32,
    pub google_sns_coin: i32,
    pub subscription_coin: i32,
    pub birth_date: Option<i32>,
    pub birth_month: Option<i32>,
    pub birth_day: Option<i32>,
    pub latest_live_deck_id: i32,
    pub main_lesson_deck_id: i32,
    pub favorite_member_id: i32,
    pub last_live_difficulty_id: i32,
    pub lp_magnification: i32,
    pub emblem_id: i32,
    pub device_token: String,
    pub tutorial_phase: i32,
    pub tutorial_end_at: i64,
    pub login_days: i32,
    pub navi_tap_count: i32,
    pub navi_tap_recover_at: i64,
    pub is_auto_mode: bool,
    pub max_score_live_difficulty_master_id: Option<i32>,
    pub live_max_score: i32,
    pub max_combo_live_difficulty_master_id: Option<i32>,
    pub live_max_combo: i32,
    pub lesson_resume_status: i32,
    pub accessory_box_additional: i32,
    pub terms_of_use_version: i32,
    pub bootstrap_sifid_check_at: i64,
    pub gdpr_version: i32,
    pub member_guild_member_master_id: Option<i32>,
    pub member_guild_last_updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserMember {
    pub member_master_id: i32,
    pub custom_background_master_id: i32,
    pub suit_master_id: i32,
    pub love_point: i32,
    pub love_point_limit: i32,
    pub love_level: i32,
    pub view_status: i32,
    pub is_new: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserCard {
    pub card_master_id: i32,
    pub level: i32,
    pub exp: i32,
    pub love_point: i32,
    pub is_favorite: bool,
    pub is_awakening: bool,
    pub is_awakening_image: bool,
    pub is_all_training_activated: bool,
    pub training_activated_cell_count: i32,
    pub max_free_passive_skill: i32,
    pub grade: i32,
    pub training_life: i32,
    pub training_attack: i32,
    pub training_dexterity: i32,
    pub active_skill_level: i32,
    pub passive_skill_a_level: i32,
    pub passive_skill_b_level: i32,
    pub passive_skill_c_level: i32,
    pub additional_passive_skill_1_id: i32,
    pub additional_passive_skill_2_id: i32,
    pub additional_passive_skill_3_id: i32,
    pub additional_passive_skill_4_id: i32,
    pub acquired_at: i32,
    pub is_new: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserSuit {
    pub suit_master_id: i32,
    pub is_new: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserLiveDeck {
    pub user_live_deck_id: i32,
    pub name: LocalizedText,
    pub card_master_id_1: Option<i32>,
    pub card_master_id_2: Option<i32>,
    pub card_master_id_3: Option<i32>,
    pub card_master_id_4: Option<i32>,
    pub card_master_id_5: Option<i32>,
    pub card_master_id_6: Option<i32>,
    pub card_master_id_7: Option<i32>,
    pub card_master_id_8: Option<i32>,
    pub card_master_id_9: Option<i32>,
    pub suit_master_id_1: Option<i32>,
    pub suit_master_id_2: Option<i32>,
    pub suit_master_id_3: Option<i32>,
    pub suit_master_id_4: Option<i32>,
    pub suit_master_id_5: Option<i32>,
    pub suit_master_id_6: Option<i32>,
    pub suit_master_id_7: Option<i32>,
    pub suit_master_id_8: Option<i32>,
    pub suit_master_id_9: Option<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserLiveParty {
    pub party_id: i32,
    pub user_live_deck_id: i32,
    pub name: LocalizedText,
    pub icon_master_id: i32,
    pub card_master_id_1: Option<i32>,
    pub card_master_id_2: Option<i32>,
    pub card_master_id_3: Option<i32>,
    pub user_accessory_id_1: Option<i64>,
    pub user_accessory_id_2: Option<i64>,
    pub user_accessory_id_3: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserLessonDeck {
    pub user_lesson_deck_id: i32,
    pub name: String,
    pub card_master_id_1: Option<i32>,
    pub card_master_id_2: Option<i32>,
    pub card_master_id_3: Option<i32>,
    pub card_master_id_4: Option<i32>,
    pub card_master_id_5: Option<i32>,
    pub card_master_id_6: Option<i32>,
    pub card_master_id_7: Option<i32>,
    pub card_master_id_8: Option<i32>,
    pub card_master_id_9: Option<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserLiveMvDeck {
    pub live_master_id: i32,
    pub member_master_id_1: Option<i32>,
    pub member_master_id_2: Option<i32>,
    pub member_master_id_3: Option<i32>,
    pub member_master_id_4: Option<i32>,
    pub member_master_id_5: Option<i32>,
    pub member_master_id_6: Option<i32>,
    pub member_master_id_7: Option<i32>,
    pub member_master_id_8: Option<i32>,
    pub member_master_id_9: Option<i32>,
    pub member_master_id_10: Option<i32>,
    pub member_master_id_11: Option<i32>,
    pub member_master_id_12: Option<i32>,
    pub suit_master_id_1: Option<i32>,
    pub suit_master_id_2: Option<i32>,
    pub suit_master_id_3: Option<i32>,
    pub suit_master_id_4: Option<i32>,
    pub suit_master_id_5: Option<i32>,
    pub suit_master_id_6: Option<i32>,
    pub suit_master_id_7: Option<i32>,
    pub suit_master_id_8: Option<i32>,
    pub suit_master_id_9: Option<i32>,
    pub suit_master_id_10: Option<i32>,
    pub suit_master_id_11: Option<i32>,
    pub suit_master_id_12: Option<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserLiveDifficulty {
    pub live_difficulty_id: i32,
    pub max_score: i32,
    pub max_combo: i32,
    pub play_count: i32,
    pub clear_count: i32,
    pub cancel_count: i32,
    pub not_cleared_count: i32,
    pub is_full_combo: bool,
    pub cleared_difficulty_achievement_1: Option<i32>,
    pub cleared_difficulty_achievement_2: Option<i32>,
    pub cleared_difficulty_achievement_3: Option<i32>,
    pub enable_autoplay: bool,
    pub is_autoplay: bool,
    pub is_new: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserAccessory {
    pub user_accessory_id: i64,
    pub accessory_master_id: i32,
    pub level: i32,
    pub exp: i32,
    pub grade: i32,
    pub attribute: i32,
    pub passive_skill_1_id: Option<i32>,
    pub passive_skill_1_level: Option<i32>,
    pub passive_skill_2_id: Option<i32>,
    pub passive_skill_2_level: Option<i32>,
    pub is_lock: bool,
    pub is_new: bool,
    pub acquired_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserMission {
    pub mission_m_id: i32,
    pub is_new: bool,
    pub mission_count: i32,
    pub is_cleared: bool,
    pub is_received_reward: bool,
    pub new_expired_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserDailyMission {
    pub mission_m_id: i32,
    pub is_new: bool,
    pub mission_start_count: i32,
    pub mission_count: i32,
    pub is_cleared: bool,
    pub is_received_reward: bool,
    pub cleared_expired_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserWeeklyMission {
    pub mission_m_id: i32,
    pub is_new: bool,
    pub mission_start_count: i32,
    pub mission_count: i32,
    pub is_cleared: bool,
    pub is_received_reward: bool,
    pub cleared_expired_at: Option<i64>,
    pub new_expired_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserEmblem {
    pub emblem_m_id: i32,
    pub is_new: bool,
    pub emblem_param: Option<String>,
    pub acquired_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserVoice {
    pub navi_voice_master_id: i32,
    pub is_new: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserCustomBackground {
    pub custom_background_master_id: i32,
    pub is_new: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserStoryMain {
    pub story_main_master_id: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserStorySide {
    pub story_side_master_id: i32,
    pub is_new: bool,
    pub acquired_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserStoryMember {
    pub story_member_master_id: i32,
    pub is_new: bool,
    pub acquired_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserStoryEventHistory {
    pub story_event_id: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserUnlockScene {
    pub unlock_scene_type: i32,
    pub status: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserSceneTips {
    pub scene_tips_type: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserRuleDescription {
    pub display_status: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserReferenceBook {
    pub reference_book_id: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserTower {
    pub tower_id: i32,
    pub cleared_floor: i32,
    pub read_floor: i32,
    pub voltage: i32,
    pub recovery_point_full_at: i64,
    pub recovery_point_last_consumed_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserSubscriptionStatus {
    pub subscription_master_id: i32,
    pub start_date: i64,
    pub expire_date: i64,
    pub platform_expire_date: i64,
    pub renewal_count: i32,
    pub continue_count: i32,
    pub subscription_pass_id: i64,
    pub attach_id: String,
    pub is_auto_renew: bool,
    pub is_done_trial: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserMemberGuild {
    pub member_guild_id: i32,
    pub member_master_id: i32,
    pub total_point: i32,
    pub support_point: i32,
    pub love_point: i32,
    pub voltage_point: i32,
    pub daily_support_point: i32,
    pub daily_support_point_reset_at: i32,
    pub daily_love_point: i32,
    pub daily_love_point_reset_at: i32,
    pub max_voltage: i64,
    pub support_point_count_reset_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserDailyTheater {
    pub daily_theater_id: i32,
    pub is_liked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserPlayList {
    pub user_play_list_id: i32,
    pub group_num: i32,
    pub live_id: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserSetProfile {
    pub user_set_profile_id: i32,
    pub voltage_live_difficulty_id: i32,
    pub commbo_live_difficulty_id: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemberLovePanel {
    pub member_id: i32,
    pub member_love_panel_cell_ids: KlabArray<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserGdprConsentedInfo {
    pub has_consented_ad_purpose_of_use: bool,
    pub has_consented_crash_report: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReproInfo {
    pub group_no: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Caution {
    pub caution_id: i64,
    pub caution_scene: i32,
    pub caution_type: i32,
    pub start_at: i64,
    pub end_at: Option<i64>,
    pub looked_at: Option<i64>,
    pub title: LocalizedText,
    pub message: LocalizedText,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveResume {
    pub live_difficulty_id: i32,
    pub deck_id: i32,
    pub consumed_lp: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserGachaTicket {
    pub ticket_master_id: i32,
    pub normal_amount: i32,
    pub apple_amount: i32,
    pub google_amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserRecoveryLp {
    pub recovery_lp_master_id: i32,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserRecoveryAp {
    pub recovery_ap_master_id: i32,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserLiveSkipTicket {
    pub ticket_master_id: i32,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserTrainingMaterial {
    pub training_material_master_id: i32,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserGradeUpItem {
    pub item_master_id: i32,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserLessonEnhancingItem {
    pub enhancing_item_id: i32,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserAccessoryLevelUpItem {
    pub accessory_level_up_item_master_id: i32,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserAccessoryRarityUpItem {
    pub accessory_rarity_up_item_master_id: i32,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserStoryEventUnlockItem {
    pub story_event_unlock_item_master_id: i32,
    pub amount: i32,
}

/// Complete SIFAS `user_model` / `user_model_diff` wire representation matching `client/user_model.go`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserModel {
    pub user_status: UserStatus,
    pub user_member_by_member_id: KlabDict<i32, UserMember>,
    pub user_card_by_card_id: KlabDict<i32, UserCard>,
    pub user_suit_by_suit_id: KlabDict<i32, UserSuit>,
    pub user_live_deck_by_id: KlabDict<i32, UserLiveDeck>,
    pub user_live_party_by_id: KlabDict<i32, UserLiveParty>,
    pub user_lesson_deck_by_id: KlabDict<i32, UserLessonDeck>,
    pub user_live_mv_deck_by_id: KlabDict<i32, UserLiveMvDeck>,
    pub user_live_mv_deck_custom_by_id: KlabDict<i32, UserLiveMvDeck>,
    pub user_live_difficulty_by_difficulty_id: KlabDict<i32, UserLiveDifficulty>,
    pub user_story_main_by_story_main_id: KlabDict<i32, UserStoryMain>,
    pub user_story_main_selected_by_story_main_cell_id: KlabDict<i32, Value>,
    pub user_voice_by_voice_id: KlabDict<i32, UserVoice>,
    pub user_emblem_by_emblem_id: KlabDict<i32, UserEmblem>,
    pub user_gacha_ticket_by_ticket_id: KlabDict<i32, UserGachaTicket>,
    pub user_gacha_point_by_point_id: KlabDict<i32, Value>,
    pub user_lesson_enhancing_item_by_item_id: KlabDict<i32, UserLessonEnhancingItem>,
    pub user_training_material_by_item_id: KlabDict<i32, UserTrainingMaterial>,
    pub user_grade_up_item_by_item_id: KlabDict<i32, UserGradeUpItem>,
    pub user_custom_background_by_id: KlabDict<i32, UserCustomBackground>,
    pub user_story_side_by_id: KlabDict<i32, UserStorySide>,
    pub user_story_member_by_id: KlabDict<i32, UserStoryMember>,
    pub user_communication_member_detail_badge_by_id: KlabDict<i32, Value>,
    pub user_story_event_history_by_id: KlabDict<i32, UserStoryEventHistory>,
    pub user_recovery_lp_by_id: KlabDict<i32, UserRecoveryLp>,
    pub user_recovery_ap_by_id: KlabDict<i32, UserRecoveryAp>,
    pub user_mission_by_mission_id: KlabDict<i32, UserMission>,
    pub user_daily_mission_by_mission_id: KlabDict<i32, UserDailyMission>,
    pub user_weekly_mission_by_mission_id: KlabDict<i32, UserWeeklyMission>,
    pub user_info_trigger_basic_by_trigger_id: KlabDict<i64, Value>,
    pub user_info_trigger_card_grade_up_by_trigger_id: KlabDict<i64, Value>,
    pub user_info_trigger_member_guild_support_item_expired_by_trigger_id: KlabDict<i64, Value>,
    pub user_info_trigger_member_love_level_up_by_trigger_id: KlabDict<i64, Value>,
    pub user_accessory_by_user_accessory_id: KlabDict<i64, UserAccessory>,
    pub user_accessory_level_up_item_by_id: KlabDict<i32, UserAccessoryLevelUpItem>,
    pub user_accessory_rarity_up_item_by_id: KlabDict<i32, UserAccessoryRarityUpItem>,
    pub user_unlock_scenes_by_enum: KlabDict<i32, UserUnlockScene>,
    pub user_scene_tips_by_enum: KlabDict<i32, UserSceneTips>,
    pub user_rule_description_by_id: KlabDict<i32, UserRuleDescription>,
    pub user_exchange_event_point_by_id: KlabDict<i32, Value>,
    pub user_school_idol_festival_id_reward_mission_by_id: KlabDict<i32, Value>,
    pub user_gps_present_received_by_id: KlabDict<i32, Value>,
    pub user_event_marathon_by_event_master_id: KlabDict<i32, Value>,
    pub user_event_mining_by_event_master_id: KlabDict<i32, Value>,
    pub user_event_coop_by_event_master_id: KlabDict<i32, Value>,
    pub user_live_skip_ticket_by_id: KlabDict<i32, UserLiveSkipTicket>,
    pub user_story_event_unlock_item_by_id: KlabDict<i32, UserStoryEventUnlockItem>,
    pub user_event_marathon_booster_by_id: KlabDict<i32, Value>,
    pub user_reference_book_by_id: KlabDict<i32, UserReferenceBook>,
    pub user_review_request_process_flow_by_id: KlabDict<i64, Value>,
    pub user_tower_by_tower_id: KlabDict<i32, UserTower>,
    pub user_recovery_tower_card_used_count_item_by_recovery_tower_card_used_count_item_master_id:
        KlabDict<i32, Value>,
    pub user_story_linkage_by_id: KlabDict<i32, Value>,
    pub user_subscription_status_by_id: KlabDict<i32, UserSubscriptionStatus>,
    pub user_story_main_part_digest_movie_by_id: KlabDict<i32, Value>,
    pub user_member_guild_by_id: KlabDict<i32, UserMemberGuild>,
    pub user_member_guild_support_item_by_id: KlabDict<i32, Value>,
    pub user_daily_theater_by_daily_theater_id: KlabDict<i32, UserDailyTheater>,
    pub user_play_list_by_id: KlabDict<i32, UserPlayList>,
    pub user_set_profile_by_id: KlabDict<i32, UserSetProfile>,
    pub user_steady_voltage_ranking_by_id: KlabDict<i32, Value>,
    pub user_sif_2_data_link_by_id: KlabDict<i32, Value>,
}
