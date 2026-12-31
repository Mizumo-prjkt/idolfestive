use anyhow::Result;
use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use idolfestive_core::RuntimeConfig;
use idolfestive_core::enums::*;
use idolfestive_gamedata::{LocaleContext, LoginBonusData};
use idolfestive_protocol::{Content, UserModel};
use idolfestive_userdata::UserDataStore;
use rand::Rng;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};

pub const PRESENT_EXPIRE_DAYS_LOGIN_BONUS: i64 = 60;

pub fn resolve_server_tz(cfg: &RuntimeConfig) -> Tz {
    cfg.parse_timezone().unwrap_or(chrono_tz::Asia::Tokyo)
}

/// Returns the local calendar day key (`YYYY-MM-DD`) in the configured server timezone.
pub fn server_day_key(cfg: &RuntimeConfig, now_utc: DateTime<Utc>) -> String {
    let tz = resolve_server_tz(cfg);
    now_utc.with_timezone(&tz).format("%Y-%m-%d").to_string()
}

fn local_midnight_timestamp(tz: Tz, date: NaiveDate, fallback: i64) -> i64 {
    date.and_hms_opt(0, 0, 0)
        .and_then(|ndt| tz.from_local_datetime(&ndt).earliest())
        .map(|dt| dt.timestamp())
        .unwrap_or(fallback)
}

/// Exact Go `subsystem/time/get_weekday_state.go` parity:
/// returns `(weekday 1=Mon..7=Sun, next_weekday_at = tomorrow 00:00:00 in configured server TZ)`.
pub fn compute_weekday_state(cfg: &RuntimeConfig, now_utc: DateTime<Utc>) -> (i32, i64) {
    let tz = resolve_server_tz(cfg);
    let local = now_utc.with_timezone(&tz);
    let weekday = local.weekday().number_from_monday() as i32;
    let tomorrow = local
        .date_naive()
        .succ_opt()
        .unwrap_or_else(|| local.date_naive() + Duration::days(1));
    let next_weekday_at = local_midnight_timestamp(tz, tomorrow, now_utc.timestamp() + 86_400);
    (weekday, next_weekday_at)
}

pub fn weekday_state_json_for(cfg: &RuntimeConfig, now_utc: DateTime<Utc>) -> Value {
    let (weekday, next_weekday_at) = compute_weekday_state(cfg, now_utc);
    json!({
        "weekday": weekday,
        "next_weekday_at": next_weekday_at
    })
}

/// Latest login bonus daily reset boundary at `00:00:00 + cfg.login_bonus_second` in configured TZ.
pub fn latest_login_bonus_time(cfg: &RuntimeConfig, now_utc: DateTime<Utc>) -> i64 {
    let tz = resolve_server_tz(cfg);
    let local = now_utc.with_timezone(&tz);
    let sec = cfg.login_bonus_second.clamp(0, 86_399) as i64;
    let today_midnight = local_midnight_timestamp(tz, local.date_naive(), now_utc.timestamp());
    let today_reset = today_midnight + sec;
    if today_reset > now_utc.timestamp() {
        let yesterday = local
            .date_naive()
            .pred_opt()
            .unwrap_or_else(|| local.date_naive() - Duration::days(1));
        local_midnight_timestamp(tz, yesterday, today_midnight - 86_400) + sec
    } else {
        today_reset
    }
}

/// Next login bonus reset boundary (one local calendar day after `latest_login_bonus_time`).
pub fn next_login_bonus_time(cfg: &RuntimeConfig, now_utc: DateTime<Utc>) -> i64 {
    let tz = resolve_server_tz(cfg);
    let latest_ts = latest_login_bonus_time(cfg, now_utc);
    let latest_local = DateTime::<Utc>::from_timestamp(latest_ts, 0)
        .unwrap_or(now_utc)
        .with_timezone(&tz);
    let next_date = latest_local
        .date_naive()
        .succ_opt()
        .unwrap_or_else(|| latest_local.date_naive() + Duration::days(1));
    let sec = cfg.login_bonus_second.clamp(0, 86_399) as i64;
    local_midnight_timestamp(tz, next_date, latest_ts + 86_400) + sec
}

fn build_navi_login_bonus_json(
    lb: &LoginBonusData,
    rewards_json: Vec<Value>,
    background_id_override: Option<i32>,
) -> Value {
    let whiteboard = match lb.whiteboard_texture_asset.as_deref() {
        Some(v) if !v.is_empty() => json!({ "v": v }),
        _ => json!({ "v": null }),
    };
    json!({
        "login_bonus_id": lb.login_bonus_id,
        "login_bonus_rewards": rewards_json,
        "background_id": background_id_override.unwrap_or(lb.background_id),
        "whiteboard_texture_asset": whiteboard,
        "start_at": lb.start_at,
        "end_at": lb.end_at,
        "max_page": 0,
        "current_page": 0
    })
}

fn build_normal_or_beginner_rewards(
    lb: &LoginBonusData,
    receiving_idx: usize,
) -> (Vec<Value>, i32, Vec<Content>) {
    let mut days: Vec<i32> = lb.day_rewards.keys().copied().collect();
    days.sort_unstable();

    let mut rewards_json = Vec::with_capacity(days.len());
    let mut receiving_day_num = 1i32;
    let mut today_contents = Vec::new();

    for (idx, day_num) in days.into_iter().enumerate() {
        let status = if idx < receiving_idx {
            LOGIN_BONUS_RECEIVE_STATUS_RECEIVED
        } else if idx == receiving_idx {
            LOGIN_BONUS_RECEIVE_STATUS_RECEIVING
        } else {
            LOGIN_BONUS_RECEIVE_STATUS_UNRECEIVED
        };
        let contents: Vec<Content> = lb
            .day_rewards
            .get(&day_num)
            .map(|rows| {
                rows.iter()
                    .map(|r| Content {
                        content_type: r.content_type,
                        content_id: r.content_id,
                        content_amount: r.content_amount,
                    })
                    .collect()
            })
            .unwrap_or_default();
        if idx == receiving_idx {
            receiving_day_num = day_num;
            today_contents = contents.clone();
        }
        rewards_json.push(json!({
            "day": day_num,
            "status": status,
            "content_grade": LOGIN_BONUS_CONTENT_GRADE_NORMAL,
            "login_bonus_contents": contents
        }));
    }

    (rewards_json, receiving_day_num, today_contents)
}

fn process_beginner_login_bonus(
    store: &UserDataStore,
    cfg: &RuntimeConfig,
    user_id: i32,
    lb: &LoginBonusData,
    now_utc: DateTime<Utc>,
    target_login_bonuses: &mut Vec<Value>,
) -> Result<()> {
    if lb.login_bonus_type != LOGIN_BONUS_TYPE_NORMAL || lb.day_rewards.is_empty() {
        return Ok(());
    }
    let mut rec = store.get_user_login_bonus(user_id, lb.login_bonus_id)?;
    let last_unlocked = latest_login_bonus_time(cfg, now_utc);
    if rec.last_received_at >= last_unlocked {
        return Ok(());
    }

    let next_idx = rec.last_received_reward + 1;
    let total_days = lb.day_rewards.len() as i32;
    if next_idx < 0 || next_idx >= total_days {
        return Ok(());
    }

    rec.last_received_at = now_utc.timestamp();
    rec.last_received_reward = next_idx;

    let (rewards_json, day_num, today_contents) =
        build_normal_or_beginner_rewards(lb, next_idx as usize);
    target_login_bonuses.push(build_navi_login_bonus_json(lb, rewards_json, None));

    let title = format!("Beginner Login Bonus (Day {})", day_num);
    for content in today_contents {
        store.add_present(user_id, content, &title, PRESENT_EXPIRE_DAYS_LOGIN_BONUS)?;
    }
    store.upsert_user_login_bonus(user_id, &rec)?;
    Ok(())
}

fn process_normal_login_bonus(
    store: &UserDataStore,
    cfg: &RuntimeConfig,
    user_id: i32,
    lb: &LoginBonusData,
    now_utc: DateTime<Utc>,
    target_login_bonuses: &mut Vec<Value>,
) -> Result<()> {
    if lb.login_bonus_type != LOGIN_BONUS_TYPE_NORMAL || lb.day_rewards.is_empty() {
        return Ok(());
    }
    let mut rec = store.get_user_login_bonus(user_id, lb.login_bonus_id)?;
    let last_unlocked = latest_login_bonus_time(cfg, now_utc);
    if rec.last_received_at >= last_unlocked {
        return Ok(());
    }

    let total_days = lb.day_rewards.len() as i32;
    let mut next_idx = rec.last_received_reward + 1;
    if next_idx < 0 || next_idx >= total_days {
        next_idx = 0;
    }

    rec.last_received_at = now_utc.timestamp();
    rec.last_received_reward = next_idx;

    let (rewards_json, day_num, today_contents) =
        build_normal_or_beginner_rewards(lb, next_idx as usize);
    target_login_bonuses.push(build_navi_login_bonus_json(lb, rewards_json, None));

    let title = format!("Daily Login Bonus (Day {})", day_num);
    for content in today_contents {
        store.add_present(user_id, content, &title, PRESENT_EXPIRE_DAYS_LOGIN_BONUS)?;
    }
    store.upsert_user_login_bonus(user_id, &rec)?;
    Ok(())
}

fn process_birthday_login_bonus(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    model: &UserModel,
    lb: &LoginBonusData,
    now_utc: DateTime<Utc>,
    target_birthday_bonuses: &mut Vec<Value>,
    target_birthday_members: &mut Vec<Value>,
) -> Result<()> {
    if lb.login_bonus_type != LOGIN_BONUS_TYPE_BIRTHDAY {
        return Ok(());
    }
    let tz = resolve_server_tz(cfg);
    let local = now_utc.with_timezone(&tz);
    let mmdd = (local.month() as i32) * 100 + (local.day() as i32);
    let Some(raw_member_ids) = locale.masterdata.members_by_birthday.get(&mmdd) else {
        return Ok(());
    };
    if raw_member_ids.is_empty() {
        return Ok(());
    }

    let mut rec = store.get_user_login_bonus(user_id, lb.login_bonus_id)?;
    let today_midnight = local_midnight_timestamp(tz, local.date_naive(), now_utc.timestamp());
    if rec.last_received_at >= today_midnight {
        return Ok(());
    }

    let mut member_ids = raw_member_ids.clone();
    member_ids.sort_unstable();

    let mut rng = rand::thread_rng();
    let mut awarded_any = false;
    let joined_guild_member = model.user_status.member_guild_member_master_id;

    for member_id in member_ids {
        let Some(scenes) = locale.masterdata.member_login_bonus_birthdays.get(&member_id) else {
            continue;
        };
        if scenes.is_empty() {
            continue;
        }
        let chosen_scene = if lb.handler_config.eq_ignore_ascii_case("latest") {
            scenes[0]
        } else {
            scenes[rng.gen_range(0..scenes.len())]
        };

        let memorial_amount = if joined_guild_member == Some(member_id) {
            75
        } else {
            50
        };
        let contents = vec![
            Content {
                content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                content_id: 18_000 + member_id,
                content_amount: 2,
            },
            Content {
                content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                content_id: 8_000 + member_id,
                content_amount: memorial_amount,
            },
            Content {
                content_type: CONTENT_TYPE_SNS_COIN,
                content_id: 0,
                content_amount: 50,
            },
        ];

        let member_name = locale
            .masterdata
            .members
            .get(&member_id)
            .map(|m| locale.dictionary.resolve(&m.name_key))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Member #{}", member_id));
        let title = format!("{} Birthday Login Bonus", member_name);
        for content in &contents {
            store.add_present(
                user_id,
                content.clone(),
                &title,
                PRESENT_EXPIRE_DAYS_LOGIN_BONUS,
            )?;
        }

        let rewards_json = vec![json!({
            "day": 1,
            "status": LOGIN_BONUS_RECEIVE_STATUS_RECEIVING,
            "content_grade": LOGIN_BONUS_CONTENT_GRADE_RARE,
            "login_bonus_contents": contents
        })];
        target_birthday_members.push(json!({
            "member_master_id": member_id,
            "suit_master_id": chosen_scene.suit_master_id
        }));
        target_birthday_bonuses.push(build_navi_login_bonus_json(
            lb,
            rewards_json,
            Some(chosen_scene.id),
        ));
        awarded_any = true;
    }

    if awarded_any {
        rec.last_received_at = now_utc.timestamp();
        rec.last_received_reward = rec.last_received_reward.saturating_add(1);
        store.upsert_user_login_bonus(user_id, &rec)?;
    }

    Ok(())
}

pub fn build_bootstrap_login_bonus(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    model: &UserModel,
) -> Result<Value> {
    build_bootstrap_login_bonus_at(store, locale, cfg, user_id, model, Utc::now())
}

pub fn build_bootstrap_login_bonus_at(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    user_id: i32,
    model: &UserModel,
    now_utc: DateTime<Utc>,
) -> Result<Value> {
    let next_receive_at = next_login_bonus_time(cfg, now_utc);
    let mut login_bonuses: Vec<Value> = Vec::new();
    let mut birthday_login_bonuses: Vec<Value> = Vec::new();
    let mut birth_day_member: Vec<Value> = Vec::new();

    if model.user_status.tutorial_phase == TUTORIAL_PHASE_TUTORIAL_END {
        let now_ts = now_utc.timestamp();
        let mut ids: Vec<i32> = locale.serverdata.login_bonuses.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(lb) = locale.serverdata.login_bonuses.get(&id) else {
                continue;
            };
            if now_ts < lb.start_at || now_ts > lb.end_at {
                continue;
            }
            match lb.handler.as_str() {
                "beginner_login_bonus" => {
                    process_beginner_login_bonus(
                        store,
                        cfg,
                        user_id,
                        lb,
                        now_utc,
                        &mut login_bonuses,
                    )?;
                }
                "normal_login_bonus" => {
                    process_normal_login_bonus(
                        store,
                        cfg,
                        user_id,
                        lb,
                        now_utc,
                        &mut login_bonuses,
                    )?;
                }
                "birthday_login_bonus" => {
                    process_birthday_login_bonus(
                        store,
                        locale,
                        cfg,
                        user_id,
                        model,
                        lb,
                        now_utc,
                        &mut birthday_login_bonuses,
                        &mut birth_day_member,
                    )?;
                }
                _ => {}
            }
        }
    }

    // Exact wire spelling from client/bootstrap_login_bonus.go (`next_login_bons_receive_at`).
    Ok(json!({
        "event_2d_login_bonuses": [],
        "login_bonuses": login_bonuses,
        "event_3d_login_bonuses": [],
        "beginner_login_bonuses": [],
        "comeback_login_bonuses": [],
        "birthday_login_bonuses": birthday_login_bonuses,
        "birth_day_member": birth_day_member,
        "next_login_bons_receive_at": next_receive_at
    }))
}

/// `/loginBonus/readLoginBonus` -> `EmptyResponse`
/// Matches Go `handler/login_bonus/read_login_bonus.go`: rewards are recorded during bootstrap
/// and acknowledged cleanly here.
pub fn handle_read_login_bonus(_raw_payload: &str) -> Value {
    json!({})
}

/// Resolved normal and daily live difficulties that can drop a specific `(content_type, content_id)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelatedLiveDrops {
    pub normal_live_difficulty_ids: Vec<i32>,
    pub daily_live_difficulty_ids: Vec<i32>,
    pub open_today_daily_live_ids: Vec<i32>,
}

/// Resolves all normal (`m_live_difficulty`) and weekday daily (`m_live_daily` +
/// `m_live_daily_difficulty`) songs whose drop tables contain `(content_type, content_id)`.
pub fn find_related_lives_for_content(
    locale: &LocaleContext,
    content_type: i32,
    content_id: i32,
    weekday: i32,
) -> RelatedLiveDrops {
    let matching_groups: HashSet<i32> = locale
        .masterdata
        .live_drop_contents
        .iter()
        .filter_map(|(&gid, rows)| {
            if rows
                .iter()
                .any(|r| r.content_type == content_type && r.content_id == content_id)
            {
                Some(gid)
            } else {
                None
            }
        })
        .collect();
    if matching_groups.is_empty() {
        return RelatedLiveDrops::default();
    }

    let mut normal_diffs = BTreeSet::new();
    for ld in locale.masterdata.live_difficulties.values() {
        let drop_gids = [
            ld.drop_content_group_id,
            ld.rare_drop_content_group_id,
            ld.additional_drop_content_group_id,
            ld.additional_rare_drop_content_group_id,
        ];
        if drop_gids
            .iter()
            .flatten()
            .any(|gid| matching_groups.contains(gid))
        {
            normal_diffs.insert(ld.live_difficulty_id);
        }
    }

    let mut daily_diffs = BTreeSet::new();
    let mut open_today_daily_lives = BTreeSet::new();
    for (&(daily_id, live_diff_id), &(drop_gid, rare_gid)) in
        &locale.masterdata.live_daily_difficulties
    {
        if matching_groups.contains(&drop_gid) || matching_groups.contains(&rare_gid) {
            daily_diffs.insert(live_diff_id);
            if let Some(daily) = locale.masterdata.live_dailies.get(&daily_id)
                && daily.weekday == weekday
            {
                open_today_daily_lives.insert(daily.live_id);
            }
        }
    }

    RelatedLiveDrops {
        normal_live_difficulty_ids: normal_diffs.into_iter().collect(),
        daily_live_difficulty_ids: daily_diffs.into_iter().collect(),
        open_today_daily_live_ids: open_today_daily_lives.into_iter().collect(),
    }
}

/// `/itemDetail/fetchItemDetailRelateLiveList` -> `FetchItemDetailRelateLiveListResponse`
/// Uses exact server-timezone `weekday_state` so the SIFAS client opens the right weekday daily
/// songs and lists live drop overrides when active.
pub fn handle_item_detail_relate_live_list(
    _locale: &LocaleContext,
    cfg: &RuntimeConfig,
) -> Value {
    handle_item_detail_relate_live_list_at(cfg, Utc::now())
}

pub fn handle_item_detail_relate_live_list_at(
    cfg: &RuntimeConfig,
    now_utc: DateTime<Utc>,
) -> Value {
    json!({
        "weekday_state": weekday_state_json_for(cfg, now_utc),
        "live_campaign_drop_contents": [],
        "live_daily_campaign_drop_contents": []
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use idolfestive_core::{DataSourceMode, RegionInitMode, ResolvedPaths};
    use idolfestive_gamedata::LocaleRegistry;
    use std::path::Path;

    fn test_locale_and_store() -> Option<(std::sync::Arc<LocaleContext>, UserDataStore, RuntimeConfig, i32)> {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let paths = ResolvedPaths::resolve(workspace, None, DataSourceMode::Auto).ok()?;
        let mut cfg = RuntimeConfig::default();
        cfg.timezone = "Asia/Tokyo".to_string();
        cfg.login_bonus_second = 4 * 3600;
        let registry = LocaleRegistry::load_for(
            &paths,
            &std::collections::HashMap::new(),
            false,
            RegionInitMode::EnOnly,
        )
        .ok()?;
        let locale = registry.get(Some("en"));
        let store = UserDataStore::open(Path::new(":memory:")).unwrap();
        let (uid, _) = store.create_new_account(&locale, &cfg, None, "").unwrap();
        Some((locale, store, cfg, uid))
    }

    #[test]
    fn login_bonus_beginner_normal_and_birthday_campaigns_match_go_rules() {
        let Some((locale, store, cfg, uid)) = test_locale_and_store() else {
            return;
        };
        let (mut model, panels) = store.load_user_model(uid).unwrap().unwrap();

        // 1. Tutorial users do not receive login bonuses.
        model.user_status.tutorial_phase = 1;
        store.save_user_model(uid, &model, &panels).unwrap();
        let day1_jst = Utc.with_ymd_and_hms(2026, 8, 2, 20, 0, 0).unwrap(); // 2026-08-03 05:00 JST (Honoka's birthday!)
        let tut_resp =
            build_bootstrap_login_bonus_at(&store, &locale, &cfg, uid, &model, day1_jst).unwrap();
        assert_eq!(tut_resp["login_bonuses"].as_array().unwrap().len(), 0);
        assert_eq!(
            tut_resp["birthday_login_bonuses"].as_array().unwrap().len(),
            0
        );
        assert_eq!(store.list_presents(uid).unwrap().len(), 0);

        // 2. Tutorial complete + joined Honoka's channel (member_id = 1) on Aug 3 JST:
        // receives Beginner Day 1, Normal Day 1, and Honoka Birthday (75 memorials + 2 mementos + 50 gems).
        model.user_status.tutorial_phase = TUTORIAL_PHASE_TUTORIAL_END;
        model.user_status.member_guild_member_master_id = Some(1);
        store.save_user_model(uid, &model, &panels).unwrap();

        let resp1 =
            build_bootstrap_login_bonus_at(&store, &locale, &cfg, uid, &model, day1_jst).unwrap();
        let lbs = resp1["login_bonuses"].as_array().unwrap();
        assert_eq!(lbs.len(), 2, "expected beginner + normal login bonus");
        assert_eq!(lbs[0]["login_bonus_id"].as_i64(), Some(1000001));
        assert_eq!(lbs[0]["whiteboard_texture_asset"]["v"].as_str(), Some(":7S"));
        assert_eq!(
            lbs[0]["login_bonus_rewards"][1]["login_bonus_contents"][0]["content_id"].as_i64(),
            Some(9002),
            "Beginner Day 2 SR Ticket must use official m_gacha_ticket ID 9002"
        );
        assert_eq!(
            lbs[0]["login_bonus_rewards"][3]["login_bonus_contents"][0]["content_id"].as_i64(),
            Some(1301),
            "Beginner Day 4 Show Candy 100 must use official m_recovery_lp ID 1301"
        );
        assert_eq!(
            lbs[0]["login_bonus_rewards"][4]["login_bonus_contents"][0]["content_id"].as_i64(),
            Some(0),
            "Star Gem content_id must be 0"
        );
        assert_eq!(
            lbs[0]["login_bonus_rewards"][0]["status"].as_i64(),
            Some(LOGIN_BONUS_RECEIVE_STATUS_RECEIVING as i64)
        );
        assert_eq!(
            lbs[0]["login_bonus_rewards"][1]["status"].as_i64(),
            Some(LOGIN_BONUS_RECEIVE_STATUS_UNRECEIVED as i64)
        );
        assert_eq!(lbs[1]["login_bonus_id"].as_i64(), Some(1000002));
        assert_eq!(lbs[1]["whiteboard_texture_asset"]["v"].as_str(), Some("/4n"));
        assert_eq!(
            lbs[1]["login_bonus_rewards"][0]["login_bonus_contents"][0]["content_id"].as_i64(),
            Some(1300),
            "Normal Day 1 Show Candy 50 must use official m_recovery_lp ID 1300"
        );

        let bdays = resp1["birthday_login_bonuses"].as_array().unwrap();
        let bmembers = resp1["birth_day_member"].as_array().unwrap();
        assert_eq!(bdays.len(), 1);
        assert_eq!(bmembers[0]["member_master_id"].as_i64(), Some(1));
        assert!(bmembers[0]["suit_master_id"].as_i64().unwrap() > 0);
        assert!(bdays[0]["background_id"].as_i64().unwrap() > 0);
        // Channel bonus gives 75 memorials (50 + 25) for Honoka.
        let bday_contents = bdays[0]["login_bonus_rewards"][0]["login_bonus_contents"]
            .as_array()
            .unwrap();
        assert_eq!(bday_contents[1]["content_id"].as_i64(), Some(8001));
        assert_eq!(bday_contents[1]["content_amount"].as_i64(), Some(75));

        // 1 Beginner + 1 Normal + 3 Birthday = 5 presents delivered.
        assert_eq!(store.list_presents(uid).unwrap().len(), 5);

        // 3. Second bootstrap on same JST day (before next 04:00 JST) awards nothing.
        let same_day = Utc.with_ymd_and_hms(2026, 8, 3, 18, 0, 0).unwrap(); // 2026-08-04 03:00 JST
        let resp_dup =
            build_bootstrap_login_bonus_at(&store, &locale, &cfg, uid, &model, same_day).unwrap();
        assert_eq!(resp_dup["login_bonuses"].as_array().unwrap().len(), 0);
        assert_eq!(
            resp_dup["birthday_login_bonuses"].as_array().unwrap().len(),
            0
        );
        assert_eq!(store.list_presents(uid).unwrap().len(), 5);

        // 4. Advance days 2..=8: Beginner completes on Day 7 and stops on Day 8; Normal wraps to Day 1 on Day 8.
        for offset_days in 1..=6 {
            let dt = day1_jst + Duration::days(offset_days);
            let r = build_bootstrap_login_bonus_at(&store, &locale, &cfg, uid, &model, dt).unwrap();
            assert_eq!(r["login_bonuses"].as_array().unwrap().len(), 2);
        }
        let day8 = day1_jst + Duration::days(7);
        let resp8 =
            build_bootstrap_login_bonus_at(&store, &locale, &cfg, uid, &model, day8).unwrap();
        let lbs8 = resp8["login_bonuses"].as_array().unwrap();
        assert_eq!(lbs8.len(), 1, "beginner bonus must stop after day 7");
        assert_eq!(lbs8[0]["login_bonus_id"].as_i64(), Some(1000002));
        assert_eq!(
            lbs8[0]["login_bonus_rewards"][0]["status"].as_i64(),
            Some(LOGIN_BONUS_RECEIVE_STATUS_RECEIVING as i64),
            "normal login bonus must wrap back to day 1 on day 8"
        );
    }

    #[test]
    fn weekday_state_uses_server_timezone_and_item_related_lives_resolve_real_drops() {
        let Some((locale, _store, cfg, _uid)) = test_locale_and_store() else {
            return;
        };

        // 2026-12-01 16:30 UTC == 2026-12-02 01:30 JST (Wednesday = 3).
        // Tomorrow midnight JST is 2026-12-03 00:00 JST == 2026-12-02 15:00 UTC.
        let now = Utc.with_ymd_and_hms(2026, 12, 1, 16, 30, 0).unwrap();
        let resp = handle_item_detail_relate_live_list_at(&cfg, now);
        assert_eq!(resp["weekday_state"]["weekday"].as_i64(), Some(3));
        let expected_midnight = Utc.with_ymd_and_hms(2026, 12, 2, 15, 0, 0).unwrap().timestamp();
        assert_eq!(
            resp["weekday_state"]["next_weekday_at"].as_i64(),
            Some(expected_midnight)
        );
        assert!(resp["live_campaign_drop_contents"].is_array());
        assert!(resp["live_daily_campaign_drop_contents"].is_array());

        // Pick a real drop item from `live_daily_difficulties` and verify related live resolution finds it.
        let mut tested_daily = false;
        for (&(daily_id, _diff_id), &(drop_gid, _rare_gid)) in
            &locale.masterdata.live_daily_difficulties
        {
            if let Some(daily) = locale.masterdata.live_dailies.get(&daily_id)
                && let Some(rows) = locale.masterdata.live_drop_contents.get(&drop_gid)
                && let Some(first) = rows.first()
            {
                let rel = find_related_lives_for_content(
                    &locale,
                    first.content_type,
                    first.content_id,
                    daily.weekday,
                );
                assert!(!rel.daily_live_difficulty_ids.is_empty());
                assert!(rel.open_today_daily_live_ids.contains(&daily.live_id));
                tested_daily = true;
                break;
            }
        }
        assert!(tested_daily, "masterdata should contain daily live drop tables");
    }

    #[test]
    fn phase_a_present_history_info_triggers_daily_plays_and_steady_voltage_work_end_to_end() {
        let Some((locale, store, mut cfg, uid)) = test_locale_and_store() else {
            return;
        };
        cfg.resource_config_type = "original".to_string();

        // 1. Present Box History: claim a gift and verify history persists in both receive & fetch.
        let pid = store
            .add_present(
                uid,
                Content {
                    content_type: CONTENT_TYPE_RECOVERY_LP,
                    content_id: 1300,
                    content_amount: 2,
                },
                "Phase A Test Gift",
                30,
            )
            .unwrap();
        let recv = crate::gameplay::handle_present_receive(
            &store,
            &locale,
            uid,
            &json!({ "ids": [pid] }).to_string(),
        )
        .unwrap();
        let recv_hist = recv["present_history_items"].as_array().unwrap();
        assert_eq!(recv_hist.len(), 1);
        assert_eq!(recv_hist[0]["content"]["content_id"].as_i64(), Some(1300));
        assert_eq!(
            recv_hist[0]["param_server"]["dot_under_text"].as_str(),
            Some("Phase A Test Gift")
        );
        let fetched = crate::gameplay::handle_present_fetch(&store, uid).unwrap();
        assert_eq!(fetched["present_history_items"].as_array().unwrap().len(), 1);

        // 2. Bootstrap user_info_trigger: event payout enqueues Marathon result trigger, bootstrap emits it,
        // and /infoTrigger/readEventMarathonResult clears it so it never repeats.
        let ev_cfg = idolfestive_userdata::ActiveEventConfig::start_now(
            30001,
            EVENT_TYPE1_MARATHON,
            3600,
            3600,
        );
        store.set_active_event(&ev_cfg).unwrap();
        let mut prog = idolfestive_userdata::UserEventProgress::default_for(30001, uid);
        prog.event_point = 25_000;
        store.save_event_progress(&prog).unwrap();
        let payout = store
            .distribute_active_event_ranking_rewards(&locale, true)
            .unwrap()
            .expect("payout");
        assert!(payout.rewarded_users >= 1);

        let boot_triggers = crate::account::build_bootstrap_user_info_trigger_json(&store, &locale, uid);
        let m_rows = boot_triggers["user_info_trigger_event_marathon_show_result_rows"]
            .as_array()
            .unwrap();
        assert_eq!(m_rows.len(), 1);
        assert_eq!(m_rows[0]["event_marathon_id"].as_i64(), Some(30001));
        let tid = m_rows[0]["trigger_id"].as_i64().unwrap();

        let _ = crate::extended::handle_info_trigger_read(
            &store,
            uid,
            "/infoTrigger/readEventMarathonResult",
            &json!({ "trigger_id": tid }).to_string(),
        )
        .unwrap();
        let after_read = crate::account::build_bootstrap_user_info_trigger_json(&store, &locale, uid);
        assert!(
            after_read["user_info_trigger_event_marathon_show_result_rows"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        // 3. Daily live play-count decrement & recovery in Original mode.
        let now_utc = Utc::now();
        let (weekday, _) = compute_weekday_state(&cfg, now_utc);
        let day_key = server_day_key(&cfg, now_utc);
        let daily = locale
            .masterdata
            .live_dailies
            .values()
            .find(|d| d.weekday == weekday)
            .expect("daily song for today's weekday");
        let _ = store.increment_live_daily_play(uid, daily.id, &day_key, 2).unwrap();
        let music_sel =
            crate::gameplay::handle_live_music_select(&store, &locale, &cfg, uid).unwrap();
        let daily_entry = music_sel["live_daily_list"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["live_daily_master_id"].as_i64() == Some(daily.id as i64))
            .expect("daily entry in live_daily_list");
        assert_eq!(
            daily_entry["remaining_play_count"].as_i64(),
            Some((daily.limit_count - 2).max(0) as i64)
        );
        let recovered = crate::extended::handle_recover_daily_live(
            &store,
            &locale,
            &cfg,
            uid,
            &json!({ "live_id": daily.live_id }).to_string(),
        )
        .unwrap();
        assert_eq!(
            recovered["live_daily"]["remaining_play_count"].as_i64(),
            Some(daily.limit_count as i64)
        );
        assert_eq!(
            recovered["live_daily"]["remaining_recovery_count"].as_i64(),
            Some((daily.max_limit_count_recover - 1).max(0) as i64)
        );

        // 4. Cross-account Steady Voltage Ranking persistence and rank lookup.
        let (uid2, _) = store.create_new_account(&locale, &cfg, None, "").unwrap();
        assert!(store.record_steady_voltage_score(uid, 10001101, 500_000).unwrap());
        assert!(store.record_steady_voltage_score(uid2, 10001101, 850_000).unwrap());
        assert!(!store.record_steady_voltage_score(uid2, 10001101, 400_000).unwrap());
        let board = store.list_steady_voltage_rankings(10001101, 10).unwrap();
        assert_eq!(board.len(), 2);
        assert_eq!(board[0].user_id, uid2);
        assert_eq!(board[0].max_voltage, 850_000);
        assert_eq!(
            store.get_steady_voltage_user_rank(10001101, uid).unwrap(),
            Some((2, 500_000))
        );
    }
}
