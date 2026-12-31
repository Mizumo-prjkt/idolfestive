#![allow(non_snake_case)]

//! Minimal Rust replacement for the legacy 4.92 MiB C++ `libUnpackIdolFestive.so`.
//!
//! Instead of extracting a 348 MiB `assets/idolfestive.zip` via `unzip -d`, this library uses
//! `UnityPlayer.unpackIdolFestive(AssetManager)` solely to seed `assets/idolfestive_bridge.json`
//! into the app's writable files folder on first launch (without overwriting user edits).
//!
//! Returning `JNI_TRUE` (1) tells `UnityPlayer.unpackAndStartIdolFestive()` to load our Rust
//! `libIdolFestive.so` bridge; returning `JNI_FALSE` (0) skips loading it cleanly (direct mode).

use std::fs;
use std::path::{Path, PathBuf};

pub const BRIDGE_ASSET_NAME: &str = "idolfestive_bridge.json";

/// Detects the current Android package name from `/proc/self/cmdline` so one `.so`
/// works uniformly for GL (`com.klab.lovelive.allstars.global`), JP (`com.klab.lovelive.allstars`),
/// and custom package IDs.
pub fn detect_package_name() -> Option<String> {
    let raw = fs::read("/proc/self/cmdline").ok()?;
    let first = raw.split(|&b| b == 0).next()?;
    let s = std::str::from_utf8(first).ok()?.trim();
    if s.is_empty() || !s.contains('.') || s.contains('/') {
        return None;
    }
    Some(s.to_string())
}

/// Seeds `config_bytes` into `dest_path` only if `dest_path` does not already exist.
pub fn seed_bridge_config_if_missing(dest_path: &Path, config_bytes: &[u8]) -> std::io::Result<bool> {
    if dest_path.exists() {
        return Ok(false);
    }
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest_path, config_bytes)?;
    Ok(true)
}

pub fn target_config_paths_for_package(pkg: &str) -> [PathBuf; 2] {
    [
        PathBuf::from(format!("/data/user/0/{}/files/{}", pkg, BRIDGE_ASSET_NAME)),
        PathBuf::from(format!(
            "/storage/emulated/0/Android/data/{}/files/{}",
            pkg, BRIDGE_ASSET_NAME
        )),
    ]
}

#[cfg(target_os = "android")]
mod android {
    use super::{BRIDGE_ASSET_NAME, detect_package_name, seed_bridge_config_if_missing, target_config_paths_for_package};
    use std::ffi::{CString, c_char, c_int, c_void};

    const ANDROID_LOG_INFO: c_int = 4;
    const ANDROID_LOG_WARN: c_int = 5;
    const AASSET_MODE_BUFFER: c_int = 3;

    #[repr(C)]
    struct AAssetManager {
        _private: [u8; 0],
    }

    #[repr(C)]
    struct AAsset {
        _private: [u8; 0],
    }

    #[link(name = "android")]
    unsafe extern "C" {
        fn AAssetManager_fromJava(env: *mut c_void, asset_manager: *mut c_void) -> *mut AAssetManager;
        fn AAssetManager_open(
            mgr: *mut AAssetManager,
            filename: *const c_char,
            mode: c_int,
        ) -> *mut AAsset;
        fn AAsset_getLength(asset: *mut AAsset) -> i64;
        fn AAsset_getBuffer(asset: *mut AAsset) -> *const c_void;
        fn AAsset_close(asset: *mut AAsset);
    }

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    fn log(is_warn: bool, msg: &str) {
        let prio = if is_warn { ANDROID_LOG_WARN } else { ANDROID_LOG_INFO };
        if let (Ok(tag), Ok(text)) = (CString::new("IdolFestiveUnpack"), CString::new(msg)) {
            unsafe {
                __android_log_write(prio, tag.as_ptr(), text.as_ptr());
            }
        }
    }

    /// Exact JNI signature invoked by `com.unity3d.player.UnityPlayer.unpackAndStartIdolFestive()`:
    /// `public static native boolean unpackIdolFestive(AssetManager assets);`
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_com_unity3d_player_UnityPlayer_unpackIdolFestive(
        env: *mut c_void,
        _clazz: *mut c_void,
        java_asset_manager: *mut c_void,
    ) -> u8 {
        if env.is_null() || java_asset_manager.is_null() {
            log(true, "unpackIdolFestive called with null JNI pointers");
            return 0;
        }

        let mgr = unsafe { AAssetManager_fromJava(env, java_asset_manager) };
        if mgr.is_null() {
            log(true, "AAssetManager_fromJava returned null");
            return 0;
        }

        let asset_name = CString::new(BRIDGE_ASSET_NAME).unwrap();
        let asset = unsafe { AAssetManager_open(mgr, asset_name.as_ptr(), AASSET_MODE_BUFFER) };
        if asset.is_null() {
            log(
                false,
                "assets/idolfestive_bridge.json not bundled; running in direct mode (skipping libIdolFestive.so)",
            );
            return 0;
        }

        let len = unsafe { AAsset_getLength(asset) };
        let buf = unsafe { AAsset_getBuffer(asset) };
        let bytes = if len > 0 && !buf.is_null() {
            unsafe { std::slice::from_raw_parts(buf as *const u8, len as usize) }.to_vec()
        } else {
            Vec::new()
        };
        unsafe { AAsset_close(asset) };

        if !bytes.is_empty()
            && let Some(pkg) = detect_package_name()
        {
            let mut seeded_any = false;
            for candidate in target_config_paths_for_package(&pkg) {
                match seed_bridge_config_if_missing(&candidate, &bytes) {
                    Ok(true) => {
                        log(false, &format!("Seeded default bridge config to {}", candidate.display()));
                        seeded_any = true;
                        break;
                    }
                    Ok(false) => {
                        log(false, &format!("Keeping existing bridge config at {}", candidate.display()));
                        seeded_any = true;
                        break;
                    }
                    Err(_) => continue,
                }
            }
            if !seeded_any {
                log(
                    true,
                    "Could not write bridge config to app storage; libIdolFestive.so will use defaults",
                );
            }
        }

        // Return JNI_TRUE so UnityPlayer proceeds to System.loadLibrary("IdolFestive").
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_bridge_config_never_overwrites_existing_user_file() {
        let dir = std::env::temp_dir().join(format!(
            "idolfestive_unpack_test_{}",
            std::process::id()
        ));
        let path = dir.join(BRIDGE_ASSET_NAME);
        let _ = fs::remove_dir_all(&dir);

        assert!(seed_bridge_config_if_missing(&path, br#"{"v":1}"#).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"v":1}"#);

        // User modifies config; second launch must NOT clobber it.
        fs::write(&path, br#"{"v":2}"#).unwrap();
        assert!(!seed_bridge_config_if_missing(&path, br#"{"v":1}"#).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"v":2}"#);

        let _ = fs::remove_dir_all(&dir);
    }
}
