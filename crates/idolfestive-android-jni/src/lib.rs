#![allow(non_snake_case)]

pub mod admin_ops;
pub mod backup;
pub mod importer;
pub mod lan_pair_listener;
pub mod local_admin;
pub mod remote_client;
pub mod runtime;

use serde::Serialize;

#[derive(Serialize)]
struct JsonEnvelope<T: Serialize> {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub fn json_ok<T: Serialize>(data: T) -> String {
    serde_json::to_string(&JsonEnvelope {
        ok: true,
        data: Some(data),
        error: None,
    })
    .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"serialization error: {}\"}}", e))
}

pub fn json_err(err: impl std::fmt::Display) -> String {
    serde_json::to_string(&JsonEnvelope::<()> {
        ok: false,
        data: None,
        error: Some(err.to_string()),
    })
    .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"unknown error\"}".to_string())
}

pub fn json_result<T: Serialize>(res: anyhow::Result<T>) -> String {
    match res {
        Ok(v) => json_ok(v),
        Err(e) => json_err(format!("{:#}", e)),
    }
}

/// Raw zero-dependency JNI bridge exporting `Java_io_idolfestive_server_NativeBridge_*`.
#[cfg(target_os = "android")]
pub mod jni_bridge {
    use super::*;
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::path::PathBuf;

    pub type JNIEnv = *const *const *const c_void;
    pub type JClass = *mut c_void;
    pub type JString = *mut c_void;
    pub type JBoolean = u8;

    // Verified against Android NDK jni.h JNINativeInterface table:
    const FN_NEW_STRING_UTF: usize = 167;
    const FN_GET_STRING_UTF_CHARS: usize = 169;
    const FN_RELEASE_STRING_UTF_CHARS: usize = 170;

    unsafe fn read_jstring(env: JNIEnv, s: JString) -> String {
        if env.is_null() || s.is_null() {
            return String::new();
        }
        unsafe {
            let vtable = *env;
            let get_chars: unsafe extern "C" fn(JNIEnv, JString, *mut JBoolean) -> *const c_char =
                std::mem::transmute(*vtable.add(FN_GET_STRING_UTF_CHARS));
            let release_chars: unsafe extern "C" fn(JNIEnv, JString, *const c_char) =
                std::mem::transmute(*vtable.add(FN_RELEASE_STRING_UTF_CHARS));
            let ptr = get_chars(env, s, std::ptr::null_mut());
            if ptr.is_null() {
                return String::new();
            }
            let out = CStr::from_ptr(ptr).to_string_lossy().into_owned();
            release_chars(env, s, ptr);
            out
        }
    }

    unsafe fn make_jstring(env: JNIEnv, text: &str) -> JString {
        if env.is_null() {
            return std::ptr::null_mut();
        }
        let cstr = CString::new(text).unwrap_or_else(|_| {
            CString::new("{\"ok\":false,\"error\":\"nul byte in response\"}").unwrap()
        });
        unsafe {
            let vtable = *env;
            let new_str: unsafe extern "C" fn(JNIEnv, *const c_char) -> JString =
                std::mem::transmute(*vtable.add(FN_NEW_STRING_UTF));
            new_str(env, cstr.as_ptr())
        }
    }

    fn catch_json(f: impl FnOnce() -> String + std::panic::UnwindSafe) -> String {
        match std::panic::catch_unwind(f) {
            Ok(s) => s,
            Err(_) => json_err("native Rust panic caught across JNI boundary"),
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_startServer(
        env: JNIEnv,
        _class: JClass,
        request_json: JString,
    ) -> JString {
        let raw = unsafe { read_jstring(env, request_json) };
        let resp = catch_json(|| {
            let res = serde_json::from_str::<runtime::StartServerRequest>(&raw)
                .map_err(anyhow::Error::from)
                .and_then(runtime::start_embedded_server);
            json_result(res)
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_stopServer(
        env: JNIEnv,
        _class: JClass,
    ) -> JString {
        let resp = catch_json(|| json_ok(runtime::stop_embedded_server()));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_getServerStatus(
        env: JNIEnv,
        _class: JClass,
    ) -> JString {
        let resp = catch_json(|| json_ok(runtime::get_server_status()));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_probeExternalServer(
        env: JNIEnv,
        _class: JClass,
        port: i32,
    ) -> JString {
        let resp = catch_json(|| {
            let p = port.clamp(1, 65535) as u16;
            json_ok(runtime::probe_external_server(p))
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_fetchRemotePublicKey(
        env: JNIEnv,
        _class: JClass,
        base_url: JString,
    ) -> JString {
        let url = unsafe { read_jstring(env, base_url) };
        let resp = catch_json(|| json_result(runtime::fetch_remote_public_key(&url)));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_startImportReceiver(
        env: JNIEnv,
        _class: JClass,
        request_json: JString,
    ) -> JString {
        let raw = unsafe { read_jstring(env, request_json) };
        let resp = catch_json(|| {
            let res = serde_json::from_str::<importer::StartImportReceiverRequest>(&raw)
                .map_err(anyhow::Error::from)
                .and_then(importer::start_import_receiver);
            json_result(res)
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_stopImportReceiver(
        env: JNIEnv,
        _class: JClass,
    ) -> JString {
        let resp = catch_json(|| json_ok(importer::stop_import_receiver()));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_getImportReceiverStatus(
        env: JNIEnv,
        _class: JClass,
    ) -> JString {
        let resp = catch_json(|| json_ok(importer::get_import_receiver_status()));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_createUserBackup(
        env: JNIEnv,
        _class: JClass,
        workspace_root: JString,
        output_zip: JString,
        include_rsa_keys: JBoolean,
    ) -> JString {
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let out = PathBuf::from(unsafe { read_jstring(env, output_zip) });
        let resp = catch_json(|| {
            json_result(backup::create_user_backup(&ws, &out, include_rsa_keys != 0))
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_restoreUserBackup(
        env: JNIEnv,
        _class: JClass,
        workspace_root: JString,
        archive_path: JString,
        restore_rsa_keys: JBoolean,
    ) -> JString {
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let arch = PathBuf::from(unsafe { read_jstring(env, archive_path) });
        let resp = catch_json(|| {
            json_result(backup::restore_user_backup(
                &ws,
                &arch,
                restore_rsa_keys != 0,
            ))
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_setWebAdminPassword(
        env: JNIEnv,
        _class: JClass,
        workspace_root: JString,
        username: JString,
        password: JString,
    ) -> JString {
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let user = unsafe { read_jstring(env, username) };
        let pass = unsafe { read_jstring(env, password) };
        let resp = catch_json(|| {
            json_result(admin_ops::set_webadmin_password(&ws, &user, &pass).map(|()| true))
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_generateRsaKeys(
        env: JNIEnv,
        _class: JClass,
        workspace_root: JString,
        key_bits: i32,
    ) -> JString {
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let bits = if key_bits >= 2048 { 2048 } else { 1024 };
        let resp = catch_json(|| json_result(admin_ops::generate_rsa_keys(&ws, bits)));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_inspectApk(
        env: JNIEnv,
        _class: JClass,
        apk_path: JString,
        workspace_root: JString,
        public_key_pem: JString,
    ) -> JString {
        let apk = PathBuf::from(unsafe { read_jstring(env, apk_path) });
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let pem_str = unsafe { read_jstring(env, public_key_pem) };
        let pem = (!pem_str.trim().is_empty()).then(|| PathBuf::from(pem_str));
        let resp = catch_json(|| {
            json_result(admin_ops::inspect_apk_for_android(&apk, &ws, pem.as_deref()))
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_patchApkUnsignedAligned(
        env: JNIEnv,
        _class: JClass,
        params_json: JString,
    ) -> JString {
        let raw = unsafe { read_jstring(env, params_json) };
        let resp = catch_json(|| {
            let res = serde_json::from_str::<admin_ops::AndroidApkPatchParams>(&raw)
                .map_err(anyhow::Error::from)
                .and_then(admin_ops::patch_apk_for_android);
            json_result(res)
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_getOrCreateClientIdentity(
        env: JNIEnv,
        _class: JClass,
        workspace_root: JString,
    ) -> JString {
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let resp = catch_json(|| json_result(remote_client::get_or_create_client_identity(&ws)));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_parsePairingBlob(
        env: JNIEnv,
        _class: JClass,
        pairing_blob: JString,
    ) -> JString {
        let raw = unsafe { read_jstring(env, pairing_blob) };
        let resp = catch_json(|| json_result(remote_client::parse_pairing_blob(&raw)));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_remoteControlCall(
        env: JNIEnv,
        _class: JClass,
        workspace_root: JString,
        pairing_blob: JString,
        host_override: JString,
        port_override: i32,
        request_json: JString,
    ) -> JString {
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let blob = unsafe { read_jstring(env, pairing_blob) };
        let host_ov_str = unsafe { read_jstring(env, host_override) };
        let host_ov = (!host_ov_str.trim().is_empty()).then_some(host_ov_str);
        let port_ov = (port_override > 0 && port_override <= 65535).then_some(port_override as u16);
        let req = unsafe { read_jstring(env, request_json) };
        let resp = catch_json(|| {
            json_result(remote_client::remote_control_call(
                &ws,
                &blob,
                host_ov.as_deref(),
                port_ov,
                &req,
            ))
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_discoverLanHosts(
        env: JNIEnv,
        _class: JClass,
        timeout_ms: i32,
        extra_broadcasts_csv: JString,
    ) -> JString {
        let ms = if timeout_ms > 0 { timeout_ms as u64 } else { 1500 };
        let csv = unsafe { read_jstring(env, extra_broadcasts_csv) };
        let extra: Vec<String> = csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let resp = catch_json(|| {
            json_result(
                remote_client::discover_lan_hosts(ms, extra)
                    .map(|hosts| serde_json::json!({ "hosts": hosts })),
            )
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_startLanPairListener(
        env: JNIEnv,
        _class: JClass,
        workspace_root: JString,
        device_name: JString,
        extra_broadcasts_csv: JString,
    ) -> JString {
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let dev = unsafe { read_jstring(env, device_name) };
        let csv = unsafe { read_jstring(env, extra_broadcasts_csv) };
        let extra: Vec<String> = csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let resp = catch_json(|| {
            json_result(lan_pair_listener::start_lan_pair_listener(&ws, &dev, extra))
        });
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_stopLanPairListener(
        env: JNIEnv,
        _class: JClass,
    ) -> JString {
        let resp = catch_json(|| json_ok(lan_pair_listener::stop_lan_pair_listener()));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_getLanPairStatus(
        env: JNIEnv,
        _class: JClass,
    ) -> JString {
        let resp = catch_json(|| json_ok(lan_pair_listener::get_lan_pair_status()));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_respondLanPair(
        env: JNIEnv,
        _class: JClass,
        accept: JBoolean,
    ) -> JString {
        let resp = catch_json(|| json_result(lan_pair_listener::respond_lan_pair(accept != 0)));
        unsafe { make_jstring(env, &resp) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_io_idolfestive_server_NativeBridge_localControlCall(
        env: JNIEnv,
        _class: JClass,
        workspace_root: JString,
        request_json: JString,
    ) -> JString {
        let ws = PathBuf::from(unsafe { read_jstring(env, workspace_root) });
        let req = unsafe { read_jstring(env, request_json) };
        let resp = catch_json(|| json_result(local_admin::local_control_call(&ws, &req)));
        unsafe { make_jstring(env, &resp) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn compliance_backup_excludes_copyrighted_assets_and_roundtrips_user_state() {
        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_android_jni_backup_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let ws_src = tmp.join("src_ws");
        let ws_dst = tmp.join("dst_ws");
        fs::create_dir_all(ws_src.join("assets/db/gl")).unwrap();
        fs::create_dir_all(ws_src.join("static")).unwrap();

        // Create real SQLite userdata.db + config.json + copyrighted decoy assets.
        let conn = rusqlite::Connection::open(ws_src.join("userdata.db")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE test_user(id INT PRIMARY KEY, name TEXT); INSERT INTO test_user VALUES (1, 'Honoka');",
        )
        .unwrap();
        drop(conn);

        let cfg = idolfestive_core::RuntimeConfig::default();
        cfg.save(&ws_src.join("config.json")).unwrap();
        fs::write(ws_src.join("sifas-gl-cdn-assets.tar"), b"COPYRIGHTED_ASSETS").unwrap();
        fs::write(ws_src.join("assets/db/gl/masterdata.db"), b"COPYRIGHTED_DB").unwrap();
        fs::write(ws_src.join("static/client.db"), b"COPYRIGHTED_STATIC").unwrap();
        fs::write(ws_src.join("privatekey.pem"), b"USER_PRIVATE_KEY").unwrap();

        let zip_path = tmp.join("user_backup.zip");
        let created = backup::create_user_backup(&ws_src, &zip_path, false).unwrap();
        assert!(created.excludes_copyrighted_assets);
        assert!(created.files_included.contains(&"userdata.db".to_string()));
        assert!(created.files_included.contains(&"config.json".to_string()));
        assert!(!created.files_included.iter().any(|f| f.contains(".tar")));
        assert!(!created.files_included.iter().any(|f| f.contains("masterdata")));
        assert!(!created.files_included.contains(&"privatekey.pem".to_string()));

        let restored = backup::restore_user_backup(&ws_dst, &zip_path, false).unwrap();
        assert!(restored.restored_files.contains(&"userdata.db".to_string()));
        assert!(restored.restored_files.contains(&"config.json".to_string()));
        assert!(!ws_dst.join("sifas-gl-cdn-assets.tar").exists());
        assert!(!ws_dst.join("assets/db/gl/masterdata.db").exists());

        let verify_conn = rusqlite::Connection::open(ws_dst.join("userdata.db")).unwrap();
        let name: String = verify_conn
            .query_row("SELECT name FROM test_user WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(name, "Honoka");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn import_receiver_enforces_pin_and_allowlist_and_streams_files() {
        assert!(importer::validate_import_rel_path("sifas-gl-cdn-assets.tar").is_ok());
        assert!(importer::validate_import_rel_path("assets/db/gl/masterdata.db").is_ok());
        assert!(importer::validate_import_rel_path("../escape.txt").is_err());
        assert!(importer::validate_import_rel_path("/etc/passwd").is_err());
        assert!(importer::validate_import_rel_path("random_unlisted.bin").is_err());

        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_android_jni_import_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let status = importer::start_import_receiver(importer::StartImportReceiverRequest {
            workspace_root: tmp.to_string_lossy().into_owned(),
            port: 0,
            allow_lan: false,
        })
        .unwrap();
        assert!(status.running);
        let pin = status.pin.clone().unwrap();
        let url = format!(
            "http://{}/import/upload?path=assets/db/gl/masterdata.db",
            status.bind_address
        );

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let client = reqwest::Client::new();
            // Wrong PIN must fail with 403.
            let bad = client
                .put(&url)
                .header("x-import-pin", "000000")
                .body("test")
                .send()
                .await
                .unwrap();
            if pin != "000000" {
                assert_eq!(bad.status(), reqwest::StatusCode::FORBIDDEN);
            }

            // Correct PIN streams file cleanly and verifies SHA-256.
            let ok = client
                .put(&url)
                .header("x-import-pin", &pin)
                .body("FAKE_MASTERDATA_BYTES")
                .send()
                .await
                .unwrap();
            assert_eq!(ok.status(), reqwest::StatusCode::OK);
            let raw_bytes = ok.bytes().await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&raw_bytes).unwrap();
            assert_eq!(body["status"], "ok");
            assert_eq!(body["bytes"], 21);
        });

        assert_eq!(
            fs::read(tmp.join("assets/db/gl/masterdata.db")).unwrap(),
            b"FAKE_MASTERDATA_BYTES"
        );
        let stopped = importer::stop_import_receiver();
        assert!(!stopped.running);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn external_server_probe_detects_live_api_ping_and_fetches_public_key() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (port_tx, port_rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(tokio::sync::Notify::new());
        let stop_bg = stop.clone();

        let h = std::thread::spawn(move || {
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                let _ = port_tx.send(port);
                let app = axum::Router::new()
                    .route(
                        "/api/ping",
                        axum::routing::get(|| async {
                            axum::Json(serde_json::json!({
                                "status": "ok",
                                "service": "idolfestive",
                                "version": "0.1.0",
                                "runtime": "termux",
                                "region_mode": "en",
                                "bind": "127.0.0.1:8080",
                                "rsa_xml_sha1": "deadbeef",
                                "pid": 42,
                                "uptime_secs": 12
                            }))
                        }),
                    )
                    .route(
                        "/api/public-key",
                        axum::routing::get(|| async {
                            axum::Json(serde_json::json!({
                                "status": "ok",
                                "service": "idolfestive",
                                "sha1": "deadbeef",
                                "pem": "-----BEGIN PUBLIC KEY-----\nTEST\n-----END PUBLIC KEY-----\n"
                            }))
                        }),
                    );
                let _ = axum::serve(listener, app)
                    .with_graceful_shutdown(async move {
                        stop_bg.notified().await;
                    })
                    .await;
            });
        });

        let port = port_rx.recv().unwrap();
        let probe = runtime::probe_external_server(port);
        assert!(probe.detected);
        assert_eq!(probe.runtime.as_deref(), Some("termux"));
        assert_eq!(probe.rsa_xml_sha1.as_deref(), Some("deadbeef"));

        let pubkey = runtime::fetch_remote_public_key(&probe.base_url).unwrap();
        assert_eq!(pubkey.sha1, "deadbeef");
        assert!(pubkey.pem.contains("BEGIN PUBLIC KEY"));

        stop.notify_waiters();
        let _ = h.join();
    }

    #[test]
    fn local_control_call_switches_cdn_and_manages_notices_without_web_admin() {
        let tmp = std::env::temp_dir().join(format!(
            "idolfestive_android_jni_local_admin_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // Switch from local offline to external CDN provider and back.
        let upd_cdn = local_admin::local_control_call(
            &tmp,
            r#"{"method":"update_server_config","cdn_server":"https://cdn.example.invalid/static/","cdn_partial_file_capability":"range_request","cdn_fallback_enabled":true,"tap_bond_gain":50}"#,
        )
        .unwrap();
        assert!(upd_cdn.ok);

        let get_cfg = local_admin::local_control_call(&tmp, r#"{"method":"get_server_config"}"#)
            .unwrap();
        assert!(get_cfg.ok);
        let data = get_cfg.data.unwrap();
        assert_eq!(data["cdn_server"], "https://cdn.example.invalid/static/");
        assert_eq!(data["cdn_partial_file_capability"], "range_request");
        assert_eq!(data["cdn_fallback_enabled"], true);
        assert_eq!(data["tap_bond_gain"], 50);
        assert_eq!(data["web_admin_enabled"], false);

        // Switch back to local idolfestive archive mode.
        let upd_local = local_admin::local_control_call(
            &tmp,
            r#"{"method":"update_server_config","cdn_server":"idolfestive","cdn_partial_file_capability":"mapped_file","cdn_fallback_enabled":false}"#,
        )
        .unwrap();
        assert!(upd_local.ok);

        // Create, list, and delete an in-game notice directly on local userdata.db.
        let before = local_admin::local_control_call(&tmp, r#"{"method":"list_notices"}"#).unwrap();
        let before_count = before.data.unwrap()["count"].as_u64().unwrap();

        let created = local_admin::local_control_call(
            &tmp,
            r#"{"method":"create_notice","category":1,"title":"Standalone Live","detail_text":"Running natively on Android","is_pinned":true}"#,
        )
        .unwrap();
        assert!(created.ok);
        let nid = created.data.unwrap()["notice_id"].as_i64().unwrap();

        let listed = local_admin::local_control_call(&tmp, r#"{"method":"list_notices"}"#).unwrap();
        assert!(listed.ok);
        let listed_data = listed.data.unwrap();
        assert_eq!(listed_data["count"].as_u64().unwrap(), before_count + 1);
        assert!(
            listed_data["notices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["notice_id"].as_i64() == Some(nid))
        );

        let deleted = local_admin::local_control_call(
            &tmp,
            &format!(r#"{{"method":"delete_notice","notice_id":{}}}"#, nid),
        )
        .unwrap();
        assert!(deleted.ok);
        assert_eq!(deleted.data.unwrap()["deleted"], true);

        let _ = fs::remove_dir_all(&tmp);
    }
}
