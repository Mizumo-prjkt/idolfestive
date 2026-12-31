use anyhow::Result;
use chrono::{TimeZone as _, Utc};
use idolfestive_core::RuntimeConfig;
use idolfestive_core::enums::{EVENT_TYPE1_MARATHON, EVENT_TYPE1_MINING};
use idolfestive_gamedata::{EventActive, LocaleContext, ScheduledTask, ServerStateStore};
use idolfestive_userdata::{ActiveEventConfig, UserDataStore};
use tracing::{info, warn};

const HOUR_SECS: i64 = 3_600;
const DAY_SECS: i64 = 86_400;

struct AutoScheduleTimings {
    rest_secs: i64,
    event_secs: i64,
    tally_secs: i64,
    result_secs: i64,
    start_of_day_secs: i64,
}

fn timings_for_period(period: &str) -> AutoScheduleTimings {
    match period.trim() {
        "1_day" => AutoScheduleTimings {
            rest_secs: HOUR_SECS,
            event_secs: DAY_SECS - HOUR_SECS * 4,
            tally_secs: HOUR_SECS,
            result_secs: HOUR_SECS * 2,
            start_of_day_secs: 15 * HOUR_SECS,
        },
        _ => AutoScheduleTimings {
            rest_secs: HOUR_SECS,
            event_secs: DAY_SECS * 6,
            tally_secs: HOUR_SECS * 3,
            result_secs: HOUR_SECS * 20,
            start_of_day_secs: 15 * HOUR_SECS,
        },
    }
}

fn event_type_for_id(locale: &LocaleContext, event_id: i32) -> Option<i32> {
    if locale.serverdata.events.marathons.contains_key(&event_id) {
        Some(EVENT_TYPE1_MARATHON)
    } else if locale.serverdata.events.minings.contains_key(&event_id) {
        Some(EVENT_TYPE1_MINING)
    } else {
        None
    }
}

fn pick_next_event_id(
    serverstate: &ServerStateStore,
    locale: &LocaleContext,
    last_event_id: Option<i32>,
) -> Option<(i32, i32)> {
    // 1. Honor manually queued events in `s_event_scheduled` first.
    if let Ok(Some(queued_id)) = serverstate.pop_next_scheduled_event_id()
        && let Some(ev_type) = event_type_for_id(locale, queued_id)
    {
        return Some((queued_id, ev_type));
    }

    // 2. Circular walk through `event_order` from `serverdata.events`.
    let order: Vec<i32> = locale
        .serverdata
        .events
        .event_order
        .iter()
        .copied()
        .filter(|id| event_type_for_id(locale, *id).is_some())
        .collect();
    if order.is_empty() {
        return None;
    }

    let next_id = match last_event_id.and_then(|last| order.iter().position(|&id| id == last)) {
        Some(pos) => order[(pos + 1) % order.len()],
        None => order[0],
    };
    event_type_for_id(locale, next_id).map(|t| (next_id, t))
}

fn handle_event_auto_scheduler(
    store: &UserDataStore,
    serverstate: &ServerStateStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    now: i64,
) -> Result<()> {
    // Never stomp an active or scheduled event that has not yet ended.
    if let Some(active) = store.get_active_event()?
        && active.end_at > now
    {
        if !active.rewards_distributed && active.result_at <= now {
            let _ = store.distribute_active_event_ranking_rewards(locale, false);
        }
        serverstate.add_scheduled_task(&ScheduledTask {
            time: active.end_at + 1,
            task_name: "event_auto_scheduler".to_string(),
            priority: 0,
            params: String::new(),
        })?;
        return Ok(());
    }

    let last_event = store.get_active_event()?;
    let last_event_id = last_event.as_ref().map(|e| e.event_id);
    let last_end_at = last_event.as_ref().map(|e| e.end_at).unwrap_or(0);

    let Some((next_event_id, next_event_type)) =
        pick_next_event_id(serverstate, locale, last_event_id)
    else {
        // No event catalog loaded; retry in an hour.
        serverstate.add_scheduled_task(&ScheduledTask {
            time: now + HOUR_SECS,
            task_name: "event_auto_scheduler".to_string(),
            priority: 0,
            params: String::new(),
        })?;
        return Ok(());
    };

    let timings = timings_for_period(&cfg.event_auto_scheduler_period);
    let tz = cfg.parse_timezone().unwrap_or(chrono_tz::Asia::Tokyo);
    let local_now = Utc
        .timestamp_opt(now, 0)
        .single()
        .unwrap_or_else(Utc::now)
        .with_timezone(&tz);
    let midnight = local_now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| tz.from_local_datetime(&naive).single())
        .map(|dt| dt.timestamp())
        .unwrap_or(now - (now % DAY_SECS));

    let mut start_at = midnight + timings.start_of_day_secs;
    while start_at > now {
        start_at -= DAY_SECS;
    }
    let min_start = if last_end_at > 0 {
        last_end_at + timings.rest_secs
    } else {
        0
    };
    while start_at < min_start {
        start_at += DAY_SECS;
    }

    let expired_at = start_at + timings.event_secs;
    let result_at = expired_at + timings.tally_secs;
    let end_at = result_at + timings.result_secs;

    let active_cfg = ActiveEventConfig {
        event_id: next_event_id,
        event_type: next_event_type,
        start_at,
        expired_at,
        result_at,
        end_at,
        enable_event_gacha: true,
        rewards_distributed: false,
        rewards_distributed_at: None,
        rewards_distributed_count: 0,
    };
    store.set_active_event(&active_cfg)?;
    serverstate.replace_active_event(&EventActive {
        event_id: next_event_id,
        event_type: next_event_type,
        start_at,
        expired_at,
        result_at,
        end_at,
    })?;

    let prefix = if next_event_type == EVENT_TYPE1_MINING {
        "event_mining"
    } else {
        "event_marathon"
    };
    serverstate.add_scheduled_task(&ScheduledTask {
        time: start_at,
        task_name: format!("{prefix}_start"),
        priority: 0,
        params: next_event_id.to_string(),
    })?;
    serverstate.add_scheduled_task(&ScheduledTask {
        time: result_at,
        task_name: format!("{prefix}_result"),
        priority: 0,
        params: next_event_id.to_string(),
    })?;

    info!(
        event_id = next_event_id,
        event_type = next_event_type,
        start_at,
        expired_at,
        result_at,
        end_at,
        period = %cfg.event_auto_scheduler_period,
        "scheduled next live event via event_auto_scheduler"
    );
    Ok(())
}

fn handle_event_start_task(store: &UserDataStore, event_id: i32) -> Result<()> {
    if event_id <= 0 {
        return Ok(());
    }
    // Reset per-event points for a clean rerun while preserving players' unlocked story chapters.
    let users = store.list_users(1000)?;
    for u in users {
        let mut prog = store.get_or_init_event_progress(event_id, u.user_id)?;
        if prog.event_point > 0 || !prog.best_scores.is_empty() || !prog.trade_counts.is_empty() {
            prog.event_point = 0;
            prog.is_first_access = true;
            prog.is_new = true;
            prog.best_scores.clear();
            prog.trade_counts.clear();
            store.save_event_progress(&prog)?;
        }
    }
    Ok(())
}

fn handle_event_result_task(
    store: &UserDataStore,
    serverstate: &ServerStateStore,
    locale: &LocaleContext,
    event_id: i32,
    is_mining: bool,
) -> Result<()> {
    let Some(active) = store.get_active_event()? else {
        return Ok(());
    };
    if active.event_id != event_id {
        return Ok(());
    }
    if let Some(summary) = store.distribute_active_event_ranking_rewards(locale, false)? {
        info!(
            event_id,
            rewarded_users = summary.rewarded_users,
            total_presents_sent = summary.total_presents_sent,
            "scheduled event result payout completed"
        );
    }
    let end_task_name = if is_mining {
        "event_mining_end"
    } else {
        "event_marathon_end"
    };
    serverstate.add_scheduled_task(&ScheduledTask {
        time: active.end_at,
        task_name: end_task_name.to_string(),
        priority: 0,
        params: event_id.to_string(),
    })?;
    Ok(())
}

fn handle_event_end_task(
    store: &UserDataStore,
    serverstate: &ServerStateStore,
    event_id: i32,
) -> Result<()> {
    let end_at = store
        .get_active_event()?
        .filter(|a| a.event_id == event_id)
        .map(|a| a.end_at)
        .unwrap_or_else(|| Utc::now().timestamp());
    serverstate.add_scheduled_task(&ScheduledTask {
        time: end_at + 1,
        task_name: "event_auto_scheduler".to_string(),
        priority: 0,
        params: String::new(),
    })?;
    Ok(())
}

/// Drains all due scheduled tasks (`time <= now`) in `serverstate.db`, matching Go's `scheduled_task` loop.
/// Caps work per call to avoid runaway loops when clocks jump forward.
pub fn process_due_scheduled_tasks(
    store: &UserDataStore,
    serverstate: &ServerStateStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    now: i64,
) -> Result<usize> {
    let mut executed = 0usize;
    const MAX_TASKS_PER_TICK: usize = 16;

    while executed < MAX_TASKS_PER_TICK {
        let Some(task) = serverstate.pop_next_due_task(now)? else {
            break;
        };
        executed += 1;
        let parsed_id = task.params.trim().parse::<i32>().unwrap_or(0);
        let res = match task.task_name.as_str() {
            "event_auto_scheduler" => {
                handle_event_auto_scheduler(store, serverstate, locale, cfg, now)
            }
            "event_marathon_start" | "event_mining_start" => {
                handle_event_start_task(store, parsed_id)
            }
            "event_marathon_result" => {
                handle_event_result_task(store, serverstate, locale, parsed_id, false)
            }
            "event_mining_result" => {
                handle_event_result_task(store, serverstate, locale, parsed_id, true)
            }
            "event_marathon_end" | "event_mining_end" => {
                handle_event_end_task(store, serverstate, parsed_id)
            }
            other => {
                warn!(task_name = other, "ignoring unknown scheduled task");
                Ok(())
            }
        };
        if let Err(err) = res {
            warn!(task_name = %task.task_name, error = %err, "scheduled task execution failed");
        }
    }

    Ok(executed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guild_challenge::{
        handle_challenge_fetch_beginner, handle_challenge_receive_reward_beginner,
        handle_fetch_emblem, handle_member_guild_cheer, handle_member_guild_join,
        handle_member_guild_ranking, handle_member_guild_top, handle_recover_ap,
        handle_recover_lp,
    };
    use crate::social::{
        handle_friend_apply, handle_friend_approve, handle_friend_fetch_list,
        handle_friend_remove, handle_live_partners_fetch, handle_live_partners_set,
    };
    use crate::tower::{
        handle_tower_fetch_top, handle_tower_ranking_fetch, handle_tower_recovery_cards,
        handle_tower_recovery_cards_all, record_tower_live_finish,
    };
    use idolfestive_core::enums::*;
    use idolfestive_core::{DataSourceMode, RegionInitMode, ResolvedPaths};
    use idolfestive_gamedata::LocaleRegistry;
    use idolfestive_protocol::{Content, UserEmblem};
    use serde_json::json;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    fn load_en_locale() -> Option<std::sync::Arc<LocaleContext>> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .to_path_buf();
        let paths = ResolvedPaths::resolve(&root, None, DataSourceMode::Auto).ok()?;
        let versions = HashMap::from([("gl".to_string(), "2d61e7b4e89961c7".to_string())]);
        let reg = LocaleRegistry::load_for(&paths, &versions, false, RegionInitMode::EnOnly).ok()?;
        reg.locales.get("en").cloned()
    }

    #[test]
    fn friends_live_partners_tower_guild_challenge_recovery_and_scheduler_parity_work() {
        let Some(locale) = load_en_locale() else {
            return;
        };
        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory userdata");
        let mut cfg = RuntimeConfig::default();
        cfg.resource_config_type = "original".to_string();
        cfg.event_auto_scheduler_period = "1_day".to_string();

        let (u1, _) = store
            .create_new_account(&locale, &cfg, Some(700_000_001), "")
            .expect("u1");
        let (u2, _) = store
            .create_new_account(&locale, &cfg, Some(700_000_002), "")
            .expect("u2");

        // 1. Friends + Live Partners
        let (_, rtype) = handle_friend_apply(
            &store,
            &locale,
            u1,
            &json!({ "user_id": u2 }).to_string(),
            false,
        )
        .expect("apply friend");
        assert_eq!(rtype, 0);
        let list_u2 = handle_friend_fetch_list(&store, u2).expect("fetch u2 list");
        assert_eq!(
            list_u2["friend_view_list"]["friend_approval_pending_list"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let (_, rtype) = handle_friend_approve(
            &store,
            &locale,
            u2,
            &json!({ "user_ids": [u1], "is_mass": false }).to_string(),
            false,
        )
        .expect("approve friend");
        assert_eq!(rtype, 0);
        assert!(store.is_friend(u1, u2).unwrap());
        assert!(store.is_friend(u2, u1).unwrap());

        let (m1, _) = store.load_user_model(u1).unwrap().unwrap();
        let any_card_id = *m1.user_card_by_card_id.map.keys().next().unwrap();
        handle_live_partners_set(
            &store,
            u1,
            &json!({ "live_partner_category_id": 1, "card_master_id": any_card_id }).to_string(),
        )
        .expect("set partner");
        let partners = handle_live_partners_fetch(&store, &locale, u2).expect("fetch partners");
        assert!(
            partners["partner_select_state"]["live_partners"]
                .as_array()
                .unwrap()
                .len()
                >= 2
        );

        handle_friend_remove(&store, u1, &json!({ "user_id": u2 }).to_string(), false)
            .expect("remove friend");
        assert!(!store.is_friend(u1, u2).unwrap());

        // 2. Tower (DLP) PP consumption, recovery, and ranking
        if let Some((&tower_id, tower)) = locale.masterdata.towers.iter().next() {
            let top = handle_tower_fetch_top(
                &store,
                &locale,
                u1,
                &json!({ "tower_id": tower_id }).to_string(),
            )
            .expect("tower top");
            assert!(top["is_show_unlock_effect"].as_bool().unwrap());

            let (mut model, panels) = store.load_user_model(u1).unwrap().unwrap();
            let bonus_floor = tower
                .floors
                .iter()
                .find(|f| f.tower_cell_type == TOWER_CELL_TYPE_BONUS_LIVE)
                .map(|f| f.floor_no)
                .unwrap_or(1);
            let res = record_tower_live_finish(
                &store,
                &locale,
                u1,
                &mut model,
                tower_id,
                bonus_floor,
                250_000,
                10_000,
                0,
                LIVE_FINISH_STATUS_SUCCEEDED,
                &[any_card_id],
            )
            .expect("record tower finish");
            store.save_user_model(u1, &model, &panels).unwrap();
            assert_eq!(res["tower_card_used_counts"].as_array().unwrap().len(), 1);

            let rec_one = handle_tower_recovery_cards(
                &store,
                &locale,
                &cfg,
                u1,
                &json!({ "tower_id": tower_id, "card_master_ids": [any_card_id] }).to_string(),
            )
            .expect("recover one");
            assert_eq!(rec_one["tower_card_used_count_rows"][0]["used_count"], 0);
            assert_eq!(rec_one["tower_card_used_count_rows"][0]["recovered_count"], 1);

            let rec_all = handle_tower_recovery_cards_all(
                &store,
                &locale,
                u1,
                &json!({ "tower_id": tower_id }).to_string(),
            )
            .expect("recover all");
            assert_eq!(rec_all["tower_card_used_count_rows"][0]["recovered_count"], 0);

            let _ranking = handle_tower_ranking_fetch(
                &store,
                u1,
                &json!({ "tower_id": tower_id }).to_string(),
            )
            .expect("tower ranking");
        }

        // 3. School Idol Channel / Member Guild
        handle_member_guild_join(&store, &locale, u1, r#"{"member_master_id":1}"#)
            .expect("join guild");
        let before_presents = store.list_presents(u1).unwrap().len();
        let cheer = handle_member_guild_cheer(&store, &locale, &cfg, u1, r#"{}"#)
            .expect("free cheer");
        assert_eq!(cheer["rewards"].as_array().unwrap().len(), 1);
        assert_eq!(store.list_presents(u1).unwrap().len(), before_presents + 1);
        let top_guild = handle_member_guild_top(&store, &locale, u1).expect("guild top");
        assert!(
            !top_guild["member_guild_top_status"]["member_guild_ranking_animation_info"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let guild_rank = handle_member_guild_ranking(&store, &locale, u1).expect("guild ranking");
        assert!(guild_rank["member_guild_ranking"]["view_year"].as_i64().unwrap() > 2020);

        // 4. Beginner Challenge Panel
        let ch = handle_challenge_fetch_beginner(&store, &locale, u1).expect("fetch challenge");
        let ch_id = ch["challenge_beginner"]["challenge_id"].as_i64().unwrap() as i32;
        if ch_id > 0 {
            let first_cell_id = ch["challenge_beginner"]["cells"][0]["cell_id"]
                .as_i64()
                .unwrap() as i32;
            let claim = handle_challenge_receive_reward_beginner(
                &store,
                &locale,
                u1,
                &json!({ "challenge_id": ch_id, "challenge_cell_id": first_cell_id }).to_string(),
            )
            .expect("claim beginner cell");
            assert!(
                claim["challenge_beginner"]["cells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["cell_id"] == first_cell_id && c["is_reward_received"] == true)
            );
        }

        // 5. LP / AP Recovery with item deduction + Emblem is_new mirror/clear
        store
            .add_content(
                u1,
                Content {
                    content_type: CONTENT_TYPE_RECOVERY_LP,
                    content_id: 1301,
                    content_amount: 5,
                },
            )
            .unwrap();
        let lp_resp = handle_recover_lp(
            &store,
            &locale,
            &cfg,
            u1,
            r#"{"content_id":1301,"count":2}"#,
        )
        .expect("recover lp");
        assert!(lp_resp["user_model"]["user_status"]["live_point_broken"].as_i64().unwrap() >= 100);
        let remaining_candy = store
            .list_contents(u1)
            .unwrap()
            .get(&(CONTENT_TYPE_RECOVERY_LP, 1301))
            .copied()
            .unwrap_or(0);
        assert_eq!(remaining_candy, 3);

        let (_, ap_rtype) = handle_recover_ap(
            &store,
            &locale,
            &cfg,
            u1,
            r#"{"content_id":2200,"count":1}"#,
        )
        .expect("recover ap at max");
        assert_eq!(ap_rtype, 1);

        let (mut m_emb, p_emb) = store.load_user_model(u1).unwrap().unwrap();
        m_emb.user_emblem_by_emblem_id.insert(
            999,
            UserEmblem {
                emblem_m_id: 999,
                is_new: true,
                ..Default::default()
            },
        );
        store.save_user_model(u1, &m_emb, &p_emb).unwrap();
        let emb_resp = handle_fetch_emblem(&store, u1).expect("fetch emblem");
        assert!(
            emb_resp["emblem_is_new_data_list"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["emblem_master_id"] == 999 && e["is_new"] == true)
        );
        let emb_resp_2 = handle_fetch_emblem(&store, u1).expect("fetch emblem 2");
        assert!(
            emb_resp_2["emblem_is_new_data_list"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["emblem_master_id"] == 999 && e["is_new"] == false)
        );

        // 6. Scheduled Task Auto-Event Runner
        let tmp_state = std::env::temp_dir().join(format!(
            "idolfestive_sched_test_{}.db",
            std::process::id()
        ));
        let serverstate = ServerStateStore::open(&tmp_state, true).expect("serverstate");
        let now = Utc::now().timestamp();
        let ran = process_due_scheduled_tasks(&store, &serverstate, &locale, &cfg, now)
            .expect("run scheduler");
        assert!(ran >= 1);
        if !locale.serverdata.events.event_order.is_empty() {
            assert!(store.get_active_event().unwrap().is_some());
        }
        let _ = std::fs::remove_file(&tmp_state);

        // 7. Atomic account deletion cleans all new parity tables too
        assert!(store.delete_account(u1).unwrap());
    }
}
