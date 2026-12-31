use idolfestive_core::{
    AuthorizedClientsStore, ControlIdentity, ControlScope, DataSourceMode, HttpRequestLog,
    PairingBlob, RegionInitMode, ResolvedPaths, RsaKeys, RuntimeConfig, authorized_clients_path,
    control_identity_path,
};
use idolfestive_gamedata::{LocaleRegistry, ServerStateStore};
use idolfestive_server::{control_listener::spawn_control_rpc_listener, state::AppState};
use idolfestive_server_jni::{local_admin::local_control_call, remote_client};
use idolfestive_userdata::UserDataStore;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, sync::Arc, time::Instant};

#[test]
fn offline_settings_and_custom_theater_survive_reopening_without_game_assets() -> anyhow::Result<()>
{
    let root = std::env::temp_dir().join(format!("idolfestive_offline_manage_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("db"))?;
    let mut config = RuntimeConfig::default();
    config.paths.db_dir = "db".into();
    config.save(&root.join("config.json"))?;
    let local = |request: Value| -> anyhow::Result<Value> {
        let response = local_control_call(&root, &request.to_string())?;
        assert!(response.ok, "{request}: {:?}", response.error);
        Ok(response.data.unwrap())
    };
    local(json!({
        "method":"update_server_config", "timezone":"Asia/Tokyo",
        "server_notice_version":5, "subscription_gold_price":1234, "auto_judge_type":14
    }))?;
    let settings = local(json!({"method":"get_server_config"}))?;
    assert_eq!(settings["server_notice_version"], 5);
    assert_eq!(settings["subscription_gold_price"], 1234);
    assert_eq!(settings["auto_judge_type"], 14);
    let invalid = local_control_call(
        &root,
        r#"{"method":"update_server_config","timezone":"invalid","server_notice_version":9}"#,
    )?;
    assert!(!invalid.ok);
    assert_eq!(local(json!({"method":"get_server_config"}))?, settings);
    let notice = local(json!({
        "method":"create_notice", "category":3, "title":"Event", "detail_text":"Starts today",
        "is_pinned":false
    }))?;
    let notice_id = &notice["notice_id"];
    local(json!({
        "method":"update_notice", "notice_id":notice_id, "category":2, "title":"Scouting",
        "detail_text":"Now available", "is_pinned":true, "show_in_new":false
    }))?;
    let notices = local(json!({"method":"list_notices"}))?;
    let edited = &notices["notices"][0];
    assert_eq!(&edited["notice_id"], notice_id);
    assert_eq!(edited["category"], 2);
    assert_eq!(edited["is_pinned"], true);
    assert_eq!(edited["show_in_new"], false);
    assert_eq!(edited["published_at"], notice["published_at"]);
    assert_eq!(
        local(json!({"method":"delete_notice","notice_id":notice_id}))?["deleted"],
        true
    );
    let created = local(json!({
        "method":"create_daily_theater_skit", "lang":"all", "year":2025, "month":1, "day":1,
        "title":"Opening", "detail_text":"Hello", "enabled":true
    }))?;
    let id = &created["skit"]["daily_theater_id"];
    local(json!({
        "method":"save_daily_theater_settings", "mode":"pinned", "pinned_id":id,
        "prefer_custom_latest":true, "include_official":false
    }))?;
    let theater = local(json!({"method":"get_daily_theater", "lang":"en"}))?;
    assert_eq!(&theater["today"]["daily_theater_id"], id);
    assert!(root.join("db/daily_theater_custom.db").is_file());
    local(json!({"method":"delete_daily_theater_skit", "id":id}))?;
    assert_eq!(
        local(json!({"method":"get_daily_theater"}))?["custom_count"],
        0
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn manage_accounts_and_events_over_rpc_then_reopen_offline() -> anyhow::Result<()> {
    let Some(reference) = std::env::var_os("IDOLFESTIVE_TEST_DATA_ROOT").map(PathBuf::from) else {
        eprintln!("Skipping live control test: IDOLFESTIVE_TEST_DATA_ROOT is not set");
        return Ok(());
    };
    if !reference.exists() {
        eprintln!("Skipping live control test: reference game data is unavailable");
        return Ok(());
    }
    let root = std::env::temp_dir().join(format!("idolfestive_manage_{}", std::process::id()));
    let phone = root.join("phone");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&phone)?;
    let paths = Arc::new(ResolvedPaths::resolve(
        &root,
        Some(&reference),
        DataSourceMode::SymlinkRef,
    )?);
    let mode = RegionInitMode::EnOnly;
    let versions = [("gl".to_owned(), "c18e802129e1e2f0".to_owned())].into();
    let state = Arc::new(AppState {
        started_at: Instant::now(),
        region_init_mode: mode,
        config: parking_lot::RwLock::new(RuntimeConfig {
            control_rpc_enabled: true,
            control_rpc_address: "127.0.0.1:0".to_owned(),
            web_admin_enabled: false,
            ..Default::default()
        }),
        config_mtime: Default::default(),
        rsa: Arc::new(RsaKeys::load(
            &paths.private_key_pem.canonical_path,
            &paths.public_key_pem.canonical_path,
        )?),
        locales: Arc::new(LocaleRegistry::load_for(&paths, &versions, false, mode)?),
        asset_index: Default::default(),
        local_cdn: Arc::new(idolfestive_clientdb::LocalCdnStore::discover(&paths, None)),
        userdata: Arc::new(UserDataStore::open(&paths.userdata_db)?),
        serverstate: Arc::new(ServerStateStore::open(&paths.serverstate_db, false)?),
        paths,
        region_reports: Default::default(),
        startup_phases: vec![],
        http_log: Arc::new(HttpRequestLog::with_default_capacity(None)),
        http_client: reqwest::Client::new(),
        web_auth: Default::default(),
        local_ipc_token: String::new(),
        run_mode: "test".into(),
        shutdown_notify: Default::default(),
    });
    let identity = ControlIdentity::load_or_create(&control_identity_path(&root))?;
    let client = remote_client::get_or_create_client_identity(&phone)?;
    let mut store = AuthorizedClientsStore::default();
    let admin = store.authorize_client("phone", &client.public_key, ControlScope::Admin)?;
    let viewer_dir = root.join("viewer");
    fs::create_dir_all(&viewer_dir)?;
    let viewer = remote_client::get_or_create_client_identity(&viewer_dir)?;
    let reader = store.authorize_client("viewer", &viewer.public_key, ControlScope::ReadOnly)?;
    store.save(&authorized_clients_path(&root))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let addr = runtime
        .block_on(spawn_control_rpc_listener(
            state.clone(),
            state.shutdown_notify.clone(),
        ))?
        .unwrap();
    let blob = PairingBlob::new(
        "test",
        "127.0.0.1",
        addr.port(),
        &identity.public_key,
        &admin.psk_b64,
    )?
    .encode()?;
    let call = |request: Value| -> anyhow::Result<Value> {
        let response =
            remote_client::remote_control_call(&phone, &blob, None, None, &request.to_string())?;
        assert!(response.ok, "{request}: {:?}", response.error);
        Ok(response.data.unwrap())
    };
    assert_eq!(
        call(json!({"method":"get_status"}))?["server_running"],
        true
    );
    let user = call(json!({"method":"create_account"}))?["user_id"]
        .as_i64()
        .unwrap();
    let read_only = PairingBlob::new(
        "viewer",
        "127.0.0.1",
        addr.port(),
        &identity.public_key,
        &reader.psk_b64,
    )?
    .encode()?;
    for request in [
        json!({"method":"get_account_detail","user_id":user}),
        json!({"method":"list_billing_receipts"}),
        json!({"method":"list_identifier_bans"}),
        json!({"method":"get_crash_report","id":1}),
        json!({"method":"delete_account","user_id":user}),
    ] {
        let denied = remote_client::remote_control_call(
            &viewer_dir,
            &read_only,
            None,
            None,
            &request.to_string(),
        )?;
        assert!(!denied.ok, "{request}");
        assert!(denied.error.unwrap().contains("Admin scope"));
    }
    call(
        json!({"method":"update_account_profile","user_id":user,"name":"Aya","free_sns_coin":123,"rank":3}),
    )?;
    let detail = call(json!({"method":"get_account_detail","user_id":user}))?;
    assert_eq!(detail["profile"]["free_sns_coin"], 123);
    assert_eq!(detail["summary"]["name"], "Aya");
    let gift = call(json!({
        "method":"add_present", "user_id":user, "content_type":10, "content_id":0, "amount":500
    }))?;
    let removed = call(json!({
        "method":"remove_presents", "user_id":user, "present_ids":[gift["present_id"]]
    }))?;
    assert_eq!(removed["removed_count"], 1);
    let events = call(json!({"method":"list_events"}))?;
    let id = events["catalog"][0]["event_id"].as_i64().unwrap();
    let started = call(json!({"method":"start_event","event_id":id,"duration_preset":"1h"}))?;
    let event = &started["active_event"];
    assert_eq!(
        event["end_at"].as_i64().unwrap() - event["result_at"].as_i64().unwrap(),
        3600
    );
    call(json!({"method":"toggle_active_event_gacha","enabled":false}))?;
    let mut progress = state
        .userdata
        .get_or_init_event_progress(id as i32, user as i32)?;
    progress.event_point = 321;
    state.userdata.save_event_progress(&progress)?;
    let ranking = call(json!({"method":"get_event_leaderboard","event_id":id}))?;
    assert_eq!(ranking["entries"][0]["event_point"], 321);
    let mut preset = events["banner_presets"][0].clone();
    preset["method"] = json!("upsert_gacha_banner");
    let banner = call(preset)?;
    let banner_id = &banner["banner"]["gacha_master_id"];
    assert!(banner_id.as_i64().unwrap() > 0);
    assert_eq!(
        call(json!({"method":"delete_gacha_banner","gacha_master_id":banner_id}))?["deleted"],
        true
    );
    assert_eq!(
        call(json!({"method":"get_catalog_summary"}))?["available"],
        true
    );
    assert!(
        call(json!({"method":"get_daily_theater","lang":"en"}))?["archive_count"]
            .as_u64()
            .unwrap()
            > 0
    );
    drop(runtime);
    drop(state);

    let local = |request: Value| -> anyhow::Result<Value> {
        let response = local_control_call(&root, &request.to_string())?;
        assert!(response.ok, "{request}: {:?}", response.error);
        Ok(response.data.unwrap())
    };
    assert_eq!(
        local(json!({"method":"get_account_detail","user_id":user}))?["profile"]["rank"],
        3
    );
    assert_eq!(
        local(json!({"method":"list_events"}))?["active_event"]["enable_event_gacha"],
        false
    );
    assert_eq!(
        local(json!({"method":"reset_event_progress","event_id":id}))?["removed"],
        1
    );
    assert_eq!(
        local(json!({"method":"get_event_leaderboard","event_id":id}))?["count"],
        0
    );
    assert!(!local_control_call(&root, r#"{"method":"start_event","event_id":1}"#)?.ok);
    fs::remove_dir_all(root)?;
    Ok(())
}
