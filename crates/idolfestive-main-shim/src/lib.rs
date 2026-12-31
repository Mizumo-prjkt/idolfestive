#![allow(non_snake_case)]

//! Clean-room 16 KB-aligned Android `libmain.so` trampoline for stock Unity IL2CPP APKs.
//!
//! Stock SIFAS APKs do not have `UnityPlayer.unpackAndStartIdolFestive()` patched into `classes.dex`.
//! When `apk_patcher` injects the Rust bridge into a stock APK, it preserves stock `libmain.so` as
//! `libmain_orig.so` and installs this tiny trampoline at `lib/arm64-v8a/libmain.so`.
//!
//! On `System.loadLibrary("main")`:
//! 1. Loads sibling `libIdolFestive.so` and invokes its `JNI_OnLoad(vm, reserved)` to seed
//!    `idolfestive_bridge.json` and start the local bridge proxy + LAN Host Seeker.
//! 2. Loads sibling `libmain_orig.so` and forwards `JNI_OnLoad(vm, reserved)` straight to stock Unity.

/// Builds a sibling library path by replacing the final path component of `self_path`.
pub fn sibling_library_path(self_path: &str, sibling_name: &str) -> Option<String> {
    let idx = self_path.rfind('/')?;
    Some(format!("{}/{}", &self_path[..idx], sibling_name))
}

#[cfg(target_os = "android")]
mod android_trampoline {
    use super::sibling_library_path;
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::atomic::{AtomicPtr, Ordering};

    const JNI_VERSION_1_6: c_int = 0x0001_0006;
    const JNI_OK: c_int = 0;
    const VM_GET_ENV: usize = 6;
    const ENV_EXCEPTION_CLEAR: usize = 17;
    const ENV_EXCEPTION_CHECK: usize = 228;
    const RTLD_NOW: c_int = 0x0002;
    const RTLD_LOCAL: c_int = 0x0000;
    const RTLD_GLOBAL: c_int = 0x0100;
    const ANDROID_LOG_INFO: c_int = 4;
    const ANDROID_LOG_WARN: c_int = 5;

    type RawVTable = *const *const c_void;

    unsafe fn clear_pending_jni_exception(vm: *mut c_void) {
        if vm.is_null() {
            return;
        }
        unsafe {
            let vm_vtable = *(vm as *mut RawVTable);
            let get_env: unsafe extern "C" fn(*mut c_void, *mut *mut c_void, c_int) -> c_int =
                std::mem::transmute_copy(&*vm_vtable.add(VM_GET_ENV));
            let mut raw_env: *mut c_void = ptr::null_mut();
            if get_env(vm, &mut raw_env, JNI_VERSION_1_6) != JNI_OK || raw_env.is_null() {
                return;
            }
            let env_vtable = *(raw_env as *mut RawVTable);
            let exc_check: unsafe extern "C" fn(*mut c_void) -> u8 =
                std::mem::transmute_copy(&*env_vtable.add(ENV_EXCEPTION_CHECK));
            if exc_check(raw_env) != 0 {
                let exc_clear: unsafe extern "C" fn(*mut c_void) =
                    std::mem::transmute_copy(&*env_vtable.add(ENV_EXCEPTION_CLEAR));
                exc_clear(raw_env);
                log(
                    true,
                    "Cleared pending JNI exception after libIdolFestive.so JNI_OnLoad",
                );
            }
        }
    }

    #[repr(C)]
    struct DlInfo {
        dli_fname: *const c_char,
        dli_fbase: *mut c_void,
        dli_sname: *const c_char,
        dli_saddr: *mut c_void,
    }

    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
    }

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    static BRIDGE_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    static ORIG_MAIN_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

    fn log(is_warn: bool, msg: &str) {
        let prio = if is_warn {
            ANDROID_LOG_WARN
        } else {
            ANDROID_LOG_INFO
        };
        if let (Ok(tag), Ok(text)) = (CString::new("IdolFestiveMainShim"), CString::new(msg)) {
            unsafe {
                __android_log_write(prio, tag.as_ptr(), text.as_ptr());
            }
        }
    }

    fn current_library_path() -> Option<String> {
        let mut info = DlInfo {
            dli_fname: ptr::null(),
            dli_fbase: ptr::null_mut(),
            dli_sname: ptr::null(),
            dli_saddr: ptr::null_mut(),
        };
        let ok = unsafe { dladdr(JNI_OnLoad as *const c_void, &mut info) };
        if ok == 0 || info.dli_fname.is_null() {
            return None;
        }
        unsafe { CStr::from_ptr(info.dli_fname) }
            .to_str()
            .ok()
            .map(ToOwned::to_owned)
    }

    fn open_sibling_so(lib_name: &str, flags: c_int) -> *mut c_void {
        if let Ok(c_name) = CString::new(lib_name) {
            let h = unsafe { dlopen(c_name.as_ptr(), flags) };
            if !h.is_null() {
                return h;
            }
        }
        if let Some(self_path) = current_library_path()
            && let Some(full) = sibling_library_path(&self_path, lib_name)
            && let Ok(c_full) = CString::new(full)
        {
            return unsafe { dlopen(c_full.as_ptr(), flags) };
        }
        ptr::null_mut()
    }

    type JniOnLoadFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
    type JniOnUnloadFn = unsafe extern "C" fn(*mut c_void, *mut c_void);

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn JNI_OnLoad(vm: *mut c_void, reserved: *mut c_void) -> c_int {
        let sym_onload = CString::new("JNI_OnLoad").unwrap();

        // 1. Load and boot IdolFestive Rust Bridge (best-effort so a bridge error never blocks Unity).
        let bridge_h = open_sibling_so("libIdolFestive.so", RTLD_NOW | RTLD_LOCAL);
        if !bridge_h.is_null() {
            BRIDGE_HANDLE.store(bridge_h, Ordering::SeqCst);
            let sym = unsafe { dlsym(bridge_h, sym_onload.as_ptr()) };
            if !sym.is_null() {
                let f: JniOnLoadFn = unsafe { std::mem::transmute(sym) };
                let _ = unsafe { f(vm, reserved) };
                unsafe { clear_pending_jni_exception(vm) };
                log(false, "Booted libIdolFestive.so via libmain.so trampoline");
            }
        } else {
            log(true, "libIdolFestive.so not found next to libmain.so; continuing in direct mode");
        }

        // 2. Forward strictly to original stock Unity libmain_orig.so.
        let orig_h = open_sibling_so("libmain_orig.so", RTLD_NOW | RTLD_GLOBAL);
        if orig_h.is_null() {
            log(true, "libmain_orig.so could not be opened");
            return JNI_VERSION_1_6;
        }
        ORIG_MAIN_HANDLE.store(orig_h, Ordering::SeqCst);
        let orig_sym = unsafe { dlsym(orig_h, sym_onload.as_ptr()) };
        if orig_sym.is_null() {
            log(true, "libmain_orig.so has no JNI_OnLoad symbol");
            return JNI_VERSION_1_6;
        }
        let orig_fn: JniOnLoadFn = unsafe { std::mem::transmute(orig_sym) };
        unsafe { orig_fn(vm, reserved) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn JNI_OnUnload(vm: *mut c_void, reserved: *mut c_void) {
        let sym_unload = CString::new("JNI_OnUnload").unwrap();
        let bridge_h = BRIDGE_HANDLE.swap(ptr::null_mut(), Ordering::SeqCst);
        if !bridge_h.is_null() {
            let sym = unsafe { dlsym(bridge_h, sym_unload.as_ptr()) };
            if !sym.is_null() {
                let f: JniOnUnloadFn = unsafe { std::mem::transmute(sym) };
                unsafe { f(vm, reserved) };
            }
        }
        let orig_h = ORIG_MAIN_HANDLE.swap(ptr::null_mut(), Ordering::SeqCst);
        if !orig_h.is_null() {
            let sym = unsafe { dlsym(orig_h, sym_unload.as_ptr()) };
            if !sym.is_null() {
                let f: JniOnUnloadFn = unsafe { std::mem::transmute(sym) };
                unsafe { f(vm, reserved) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_sibling_so_paths_for_extracted_and_apk_embedded_libs() {
        assert_eq!(
            sibling_library_path("/data/app/pkg/lib/arm64/libmain.so", "libmain_orig.so").as_deref(),
            Some("/data/app/pkg/lib/arm64/libmain_orig.so")
        );
        assert_eq!(
            sibling_library_path(
                "/data/app/pkg/base.apk!/lib/arm64-v8a/libmain.so",
                "libIdolFestive.so"
            )
            .as_deref(),
            Some("/data/app/pkg/base.apk!/lib/arm64-v8a/libIdolFestive.so")
        );
    }
}
