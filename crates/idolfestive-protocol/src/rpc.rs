use idolfestive_core::{KlabArray, KlabList};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::models::{
    Caution, LiveResume, MemberLovePanel, ReproInfo, UserGdprConsentedInfo, UserModel,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StartupRequest {
    #[serde(default)]
    pub mask: String,
    #[serde(default)]
    pub resemara_detection_identifier: String,
    #[serde(default)]
    pub time_difference: i32,
    #[serde(default)]
    pub recaptcha_token: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StartupResponse {
    pub user_id: i32,
    pub authorization_key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoginRequest {
    #[serde(default)]
    pub user_id: i32,
    #[serde(default)]
    pub auth_count: i32,
    #[serde(default)]
    pub mask: String,
    #[serde(default)]
    pub asset_state: String,
    #[serde(default)]
    pub recaptcha_token: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InvalidAuthCountResponse {
    pub authorization_count: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoginResponse {
    pub session_key: String,
    pub user_model: UserModel,
    pub is_platform_service_linked: bool,
    pub last_timestamp: i64,
    pub cautions: KlabList<Caution>,
    pub show_home_caution: bool,
    pub live_resume: Option<LiveResume>,
    pub from_eea: bool,
    pub gdpr_consented_info: UserGdprConsentedInfo,
    pub member_love_panels: KlabArray<MemberLovePanel>,
    pub check_maintenance: bool,
    pub repro_info: ReproInfo,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GetPackUrlRequest {
    #[serde(default)]
    pub pack_names: KlabList<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GetPackUrlResponse {
    pub url_list: KlabList<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FetchBootstrapRequest {
    #[serde(default)]
    pub bootstrap_fetch_types: KlabArray<i32>,
    #[serde(default)]
    pub device_token: String,
    #[serde(default)]
    pub device_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserInfoTriggerPayload {
    pub user_info_trigger_member_guild_ranking_show_result_rows: KlabList<Value>,
    pub user_info_trigger_event_marathon_show_result_rows: KlabList<Value>,
    pub user_info_trigger_event_mining_show_result_rows: KlabList<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FetchBootstrapResponse {
    pub user_model_diff: UserModel,
    pub user_info_trigger: UserInfoTriggerPayload,
    pub billing_state_info: Value,
    pub fetch_bootstrap_banner_response: Value,
    pub fetch_bootstrap_new_badge_response: Option<Value>,
    pub fetch_bootstrap_pickup_info_response: Value,
    pub fetch_bootstrap_expired_item_response: Option<Value>,
    pub fetch_bootstrap_login_bonus_response: Option<Value>,
    pub fetch_bootstrap_notice_response: Option<Value>,
    pub fetch_bootstrap_subscription_response: Value,
    pub mission_beginner_master_id: Option<i32>,
    pub show_challenge_beginner_button: bool,
    pub challenge_beginner_completed_ids: KlabList<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserModelDiffResponse {
    pub user_model_diff: UserModel,
}
