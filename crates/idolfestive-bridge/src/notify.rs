use parking_lot::Mutex;
use std::sync::Arc;

/// Sink for user-visible Toast notifications (Android UI-thread Toast via JNI, or recorder in tests).
pub trait BridgeNotifier: Send + Sync + 'static {
    fn show_toast(&self, message: &str);
    fn log_info(&self, message: &str);
    fn log_warn(&self, message: &str);
}

#[derive(Default)]
pub struct RecordingNotifier {
    pub toasts: Mutex<Vec<String>>,
}

impl RecordingNotifier {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn snapshot(&self) -> Vec<String> {
        self.toasts.lock().clone()
    }
}

impl BridgeNotifier for RecordingNotifier {
    fn show_toast(&self, message: &str) {
        self.toasts.lock().push(message.to_string());
    }

    fn log_info(&self, message: &str) {
        tracing::info!(target: "idolfestive_bridge", "{}", message);
    }

    fn log_warn(&self, message: &str) {
        tracing::warn!(target: "idolfestive_bridge", "{}", message);
    }
}

#[cfg(target_os = "android")]
pub mod android_jni {
    use super::BridgeNotifier;
    use parking_lot::Mutex;
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    pub const JNI_VERSION_1_6: c_int = 0x0001_0006;
    const JNI_OK: c_int = 0;
    const JNI_EDETACHED: c_int = -2;
    const ANDROID_LOG_INFO: c_int = 4;
    const ANDROID_LOG_WARN: c_int = 5;
    const TOAST_LENGTH_LONG: c_int = 1;
    const TOAST_LOOPER_KEEPALIVE_MS: u64 = 4_500;

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    pub fn android_log_write(is_warn: bool, msg: &str) {
        let prio = if is_warn {
            ANDROID_LOG_WARN
        } else {
            ANDROID_LOG_INFO
        };
        if let (Ok(tag), Ok(text)) = (CString::new("IdolFestiveBridge"), CString::new(msg)) {
            unsafe {
                __android_log_write(prio, tag.as_ptr(), text.as_ptr());
            }
        }
    }

    pub type JavaVM = *const *const c_void;
    pub type JNIEnv = *const *const c_void;
    pub type JClass = *mut c_void;
    pub type JObject = *mut c_void;
    pub type JString = *mut c_void;
    pub type JMethodID = *mut c_void;
    pub type JFieldID = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    union JValue {
        i: c_int,
        l: JObject,
        _pad: u64,
    }

    impl JValue {
        const fn obj(l: JObject) -> Self {
            Self { l }
        }

        const fn int(i: c_int) -> Self {
            Self { i }
        }
    }

    // Standard JNIInvokeInterface function table indices (NDK jni.h ABI):
    // 4: AttachCurrentThread(JavaVM*, JNIEnv**, void*) -> jint
    // 5: DetachCurrentThread(JavaVM*) -> jint
    // 6: GetEnv(JavaVM*, void**, jint) -> jint
    const VM_ATTACH_CURRENT_THREAD: usize = 4;
    const VM_DETACH_CURRENT_THREAD: usize = 5;
    const VM_GET_ENV: usize = 6;

    // Standard JNINativeInterface function table indices (verified against NDK 30 jni.h):
    // 6:   FindClass(JNIEnv*, const char*) -> jclass
    // 17:  ExceptionClear(JNIEnv*) -> void
    // 21:  NewGlobalRef(JNIEnv*, jobject) -> jobject
    // 22:  DeleteGlobalRef(JNIEnv*, jobject) -> void
    // 23:  DeleteLocalRef(JNIEnv*, jobject) -> void
    // 33:  GetMethodID(JNIEnv*, jclass, const char*, const char*) -> jmethodID
    // 36:  CallObjectMethodA(JNIEnv*, jobject, jmethodID, const jvalue*) -> jobject
    // 63:  CallVoidMethodA(JNIEnv*, jobject, jmethodID, const jvalue*) -> void
    // 113: GetStaticMethodID(JNIEnv*, jclass, const char*, const char*) -> jmethodID
    // 116: CallStaticObjectMethodA(JNIEnv*, jclass, jmethodID, const jvalue*) -> jobject
    // 143: CallStaticVoidMethodA(JNIEnv*, jclass, jmethodID, const jvalue*) -> void
    // 144: GetStaticFieldID(JNIEnv*, jclass, const char*, const char*) -> jfieldID
    // 145: GetStaticObjectField(JNIEnv*, jclass, jfieldID) -> jobject
    // 167: NewStringUTF(JNIEnv*, const char*) -> jstring
    // 228: ExceptionCheck(JNIEnv*) -> jboolean
    const ENV_FIND_CLASS: usize = 6;
    const ENV_EXCEPTION_CLEAR: usize = 17;
    const ENV_NEW_GLOBAL_REF: usize = 21;
    const ENV_DELETE_GLOBAL_REF: usize = 22;
    const ENV_DELETE_LOCAL_REF: usize = 23;
    const ENV_GET_METHOD_ID: usize = 33;
    const ENV_CALL_OBJECT_METHOD_A: usize = 36;
    const ENV_CALL_VOID_METHOD_A: usize = 63;
    const ENV_GET_STATIC_METHOD_ID: usize = 113;
    const ENV_CALL_STATIC_OBJECT_METHOD_A: usize = 116;
    const ENV_CALL_STATIC_VOID_METHOD_A: usize = 143;
    const ENV_GET_STATIC_FIELD_ID: usize = 144;
    const ENV_GET_STATIC_OBJECT_FIELD: usize = 145;
    const ENV_NEW_STRING_UTF: usize = 167;
    const ENV_EXCEPTION_CHECK: usize = 228;

    /// Patched-DEX fast path (`UnityPlayer.idolfestiveAlert(String)`).
    struct UnityAlertHook {
        vm: *mut JavaVM,
        unity_player_global: JClass,
        alert_method: JMethodID,
    }

    unsafe impl Send for UnityAlertHook {}
    unsafe impl Sync for UnityAlertHook {}

    /// Pure stock Android SDK JNI Toast path (zero classes.dex modification required).
    struct NativeToastHook {
        vm: *mut JavaVM,
        unity_player_global: JClass,
        unity_current_activity_field: Option<JFieldID>,
        activity_thread_global: Option<JClass>,
        current_application_method: Option<JMethodID>,
        context_get_app_context_method: Option<JMethodID>,
        toast_class_global: JClass,
        toast_make_text: JMethodID,
        toast_show: JMethodID,
        looper_class_global: JClass,
        looper_prepare: JMethodID,
        looper_my_looper: JMethodID,
        looper_loop: JMethodID,
        looper_quit_safely: JMethodID,
        queue_tx: Mutex<Option<Sender<String>>>,
    }

    unsafe impl Send for NativeToastHook {}
    unsafe impl Sync for NativeToastHook {}

    enum JniToastBackend {
        UnityAlert(Arc<UnityAlertHook>),
        NativeToast(Arc<NativeToastHook>),
    }

    static HOOK: OnceLock<Mutex<Option<JniToastBackend>>> = OnceLock::new();

    fn hook_cell() -> &'static Mutex<Option<JniToastBackend>> {
        HOOK.get_or_init(|| Mutex::new(None))
    }

    unsafe fn env_fn<T: Copy>(env: *mut JNIEnv, index: usize) -> T {
        unsafe {
            let vtable = *env;
            let slot = vtable.add(index);
            std::mem::transmute_copy::<*const c_void, T>(&*slot)
        }
    }

    unsafe fn vm_fn<T: Copy>(vm: *mut JavaVM, index: usize) -> T {
        unsafe {
            let vtable = *vm;
            let slot = vtable.add(index);
            std::mem::transmute_copy::<*const c_void, T>(&*slot)
        }
    }

    unsafe fn clear_exception_if_any(env: *mut JNIEnv) -> bool {
        unsafe {
            let check: unsafe extern "C" fn(*mut JNIEnv) -> u8 = env_fn(env, ENV_EXCEPTION_CHECK);
            if check(env) != 0 {
                let clear: unsafe extern "C" fn(*mut JNIEnv) = env_fn(env, ENV_EXCEPTION_CLEAR);
                clear(env);
                return true;
            }
            false
        }
    }

    unsafe fn find_global_class(env: *mut JNIEnv, name: &str) -> Option<JClass> {
        let c_name = CString::new(name).ok()?;
        unsafe {
            let find_class: unsafe extern "C" fn(*mut JNIEnv, *const c_char) -> JClass =
                env_fn(env, ENV_FIND_CLASS);
            let new_global_ref: unsafe extern "C" fn(*mut JNIEnv, JObject) -> JObject =
                env_fn(env, ENV_NEW_GLOBAL_REF);
            let delete_local_ref: unsafe extern "C" fn(*mut JNIEnv, JObject) =
                env_fn(env, ENV_DELETE_LOCAL_REF);

            let local = find_class(env, c_name.as_ptr());
            if clear_exception_if_any(env) || local.is_null() {
                if !local.is_null() {
                    delete_local_ref(env, local);
                }
                return None;
            }
            let global = new_global_ref(env, local);
            delete_local_ref(env, local);
            if clear_exception_if_any(env) || global.is_null() {
                None
            } else {
                Some(global)
            }
        }
    }

    unsafe fn get_static_method(
        env: *mut JNIEnv,
        cls: JClass,
        name: &str,
        sig: &str,
    ) -> Option<JMethodID> {
        let c_name = CString::new(name).ok()?;
        let c_sig = CString::new(sig).ok()?;
        unsafe {
            let f: unsafe extern "C" fn(
                *mut JNIEnv,
                JClass,
                *const c_char,
                *const c_char,
            ) -> JMethodID = env_fn(env, ENV_GET_STATIC_METHOD_ID);
            let mid = f(env, cls, c_name.as_ptr(), c_sig.as_ptr());
            if clear_exception_if_any(env) || mid.is_null() {
                None
            } else {
                Some(mid)
            }
        }
    }

    unsafe fn get_method(
        env: *mut JNIEnv,
        cls: JClass,
        name: &str,
        sig: &str,
    ) -> Option<JMethodID> {
        let c_name = CString::new(name).ok()?;
        let c_sig = CString::new(sig).ok()?;
        unsafe {
            let f: unsafe extern "C" fn(
                *mut JNIEnv,
                JClass,
                *const c_char,
                *const c_char,
            ) -> JMethodID = env_fn(env, ENV_GET_METHOD_ID);
            let mid = f(env, cls, c_name.as_ptr(), c_sig.as_ptr());
            if clear_exception_if_any(env) || mid.is_null() {
                None
            } else {
                Some(mid)
            }
        }
    }

    unsafe fn get_static_field(
        env: *mut JNIEnv,
        cls: JClass,
        name: &str,
        sig: &str,
    ) -> Option<JFieldID> {
        let c_name = CString::new(name).ok()?;
        let c_sig = CString::new(sig).ok()?;
        unsafe {
            let f: unsafe extern "C" fn(
                *mut JNIEnv,
                JClass,
                *const c_char,
                *const c_char,
            ) -> JFieldID = env_fn(env, ENV_GET_STATIC_FIELD_ID);
            let fid = f(env, cls, c_name.as_ptr(), c_sig.as_ptr());
            if clear_exception_if_any(env) || fid.is_null() {
                None
            } else {
                Some(fid)
            }
        }
    }

    unsafe fn attach_env(vm: *mut JavaVM) -> Option<(*mut JNIEnv, bool)> {
        unsafe {
            let get_env: unsafe extern "C" fn(*mut JavaVM, *mut *mut c_void, c_int) -> c_int =
                vm_fn(vm, VM_GET_ENV);
            let mut raw_env: *mut c_void = ptr::null_mut();
            match get_env(vm, &mut raw_env, JNI_VERSION_1_6) {
                JNI_OK if !raw_env.is_null() => Some((raw_env as *mut JNIEnv, false)),
                JNI_EDETACHED => {
                    let attach: unsafe extern "C" fn(
                        *mut JavaVM,
                        *mut *mut JNIEnv,
                        *mut c_void,
                    ) -> c_int = vm_fn(vm, VM_ATTACH_CURRENT_THREAD);
                    let mut env_ptr: *mut JNIEnv = ptr::null_mut();
                    if attach(vm, &mut env_ptr, ptr::null_mut()) == JNI_OK && !env_ptr.is_null() {
                        Some((env_ptr, true))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
    }

    unsafe fn detach_if_needed(vm: *mut JavaVM, attached_here: bool) {
        if attached_here {
            unsafe {
                let detach: unsafe extern "C" fn(*mut JavaVM) -> c_int =
                    vm_fn(vm, VM_DETACH_CURRENT_THREAD);
                let _ = detach(vm);
            }
        }
    }

    unsafe fn delete_global_ref_opt(env: *mut JNIEnv, obj: Option<JObject>) {
        if let Some(o) = obj
            && !o.is_null()
        {
            unsafe {
                let del: unsafe extern "C" fn(*mut JNIEnv, JObject) =
                    env_fn(env, ENV_DELETE_GLOBAL_REF);
                del(env, o);
            }
        }
    }

    /// Initializes the JNI Toast hook during `JNI_OnLoad`.
    /// 1. Prefers `UnityPlayer.idolfestiveAlert(String)` when running in a community-patched DEX APK.
    /// 2. Automatically falls back to pure Android SDK `android.widget.Toast` + `android.os.Looper`
    ///    when running in a clean stock APK booted via `libmain.so` trampoline (no DEX patching needed).
    /// Returns true if `UnityPlayer` was found (embedded Unity APK mode).
    pub unsafe fn init_unity_toast_hook(vm: *mut JavaVM) -> bool {
        if vm.is_null() {
            return false;
        }
        unsafe {
            let get_env: unsafe extern "C" fn(*mut JavaVM, *mut *mut c_void, c_int) -> c_int =
                vm_fn(vm, VM_GET_ENV);
            let mut raw_env: *mut c_void = ptr::null_mut();
            if get_env(vm, &mut raw_env, JNI_VERSION_1_6) != JNI_OK || raw_env.is_null() {
                android_log_write(true, "JNI_OnLoad could not acquire JNIEnv");
                return false;
            }
            let env = raw_env as *mut JNIEnv;

            let Some(unity_global) = find_global_class(env, "com/unity3d/player/UnityPlayer")
            else {
                android_log_write(
                    false,
                    "UnityPlayer class not present; running in standalone library mode",
                );
                return false;
            };

            // Path 1: Legacy community-patched APK with UnityPlayer.idolfestiveAlert(String)
            if let Some(alert_method) =
                get_static_method(env, unity_global, "idolfestiveAlert", "(Ljava/lang/String;)V")
            {
                *hook_cell().lock() = Some(JniToastBackend::UnityAlert(Arc::new(UnityAlertHook {
                    vm,
                    unity_player_global: unity_global,
                    alert_method,
                })));
                android_log_write(false, "Initialized UnityPlayer.idolfestiveAlert Toast JNI hook");
                return true;
            }

            // Path 2: Clean stock APK (unmodified classes.dex) using standard Android SDK Toast + Looper
            let unity_current_activity_field = get_static_field(
                env,
                unity_global,
                "currentActivity",
                "Landroid/app/Activity;",
            );
            let activity_thread_global = find_global_class(env, "android/app/ActivityThread");
            let current_application_method = activity_thread_global.and_then(|cls| {
                get_static_method(env, cls, "currentApplication", "()Landroid/app/Application;")
            });
            let context_class = find_global_class(env, "android/content/Context");
            let context_get_app_context_method = context_class.and_then(|cls| {
                get_method(
                    env,
                    cls,
                    "getApplicationContext",
                    "()Landroid/content/Context;",
                )
            });
            delete_global_ref_opt(env, context_class);

            let toast_class = find_global_class(env, "android/widget/Toast");
            let looper_class = find_global_class(env, "android/os/Looper");

            let native_ready = toast_class.and_then(|t_cls| {
                let l_cls = looper_class?;
                let toast_make_text = get_static_method(
                    env,
                    t_cls,
                    "makeText",
                    "(Landroid/content/Context;Ljava/lang/CharSequence;I)Landroid/widget/Toast;",
                )?;
                let toast_show = get_method(env, t_cls, "show", "()V")?;
                let looper_prepare = get_static_method(env, l_cls, "prepare", "()V")?;
                let looper_my_looper =
                    get_static_method(env, l_cls, "myLooper", "()Landroid/os/Looper;")?;
                let looper_loop = get_static_method(env, l_cls, "loop", "()V")?;
                let looper_quit_safely = get_method(env, l_cls, "quitSafely", "()V")?;
                Some((
                    t_cls,
                    toast_make_text,
                    toast_show,
                    l_cls,
                    looper_prepare,
                    looper_my_looper,
                    looper_loop,
                    looper_quit_safely,
                ))
            });

            if let Some((
                toast_class_global,
                toast_make_text,
                toast_show,
                looper_class_global,
                looper_prepare,
                looper_my_looper,
                looper_loop,
                looper_quit_safely,
            )) = native_ready
            {
                let (tx, rx) = mpsc::channel::<String>();
                let hook = Arc::new(NativeToastHook {
                    vm,
                    unity_player_global: unity_global,
                    unity_current_activity_field,
                    activity_thread_global,
                    current_application_method,
                    context_get_app_context_method,
                    toast_class_global,
                    toast_make_text,
                    toast_show,
                    looper_class_global,
                    looper_prepare,
                    looper_my_looper,
                    looper_loop,
                    looper_quit_safely,
                    queue_tx: Mutex::new(Some(tx)),
                });
                let worker_hook = Arc::clone(&hook);
                let _ = std::thread::Builder::new()
                    .name("idolfestive-toast-q".to_string())
                    .spawn(move || {
                        while let Ok(msg) = rx.recv() {
                            let h = Arc::clone(&worker_hook);
                            let handle = std::thread::Builder::new()
                                .name("idolfestive-toast".to_string())
                                .spawn(move || {
                                    show_native_android_toast(&h, &msg);
                                });
                            if let Ok(t) = handle {
                                let _ = t.join();
                            }
                        }
                    });
                *hook_cell().lock() = Some(JniToastBackend::NativeToast(hook));
                android_log_write(
                    false,
                    "Initialized native Android Toast JNI fallback (stock APK mode, no DEX patch needed)",
                );
                return true;
            }

            delete_global_ref_opt(env, Some(unity_global));
            delete_global_ref_opt(env, activity_thread_global);
            delete_global_ref_opt(env, toast_class);
            delete_global_ref_opt(env, looper_class);
            android_log_write(
                true,
                "Could not initialize Android Toast JNI hook; toast alerts will log to logcat only",
            );
            true
        }
    }

    /// Resolves an Android `Context` suitable for `Toast.makeText(...)` without any custom DEX code.
    /// Waits briefly for `UnityPlayer.currentActivity` on early launch so the Toast is displayed
    /// visibly over the foreground game window (and satisfies Android 11+ foreground Toast rules).
    unsafe fn acquire_toast_context(env: *mut JNIEnv, hook: &NativeToastHook) -> Option<JObject> {
        unsafe {
            let get_static_obj_field: unsafe extern "C" fn(*mut JNIEnv, JClass, JFieldID) -> JObject =
                env_fn(env, ENV_GET_STATIC_OBJECT_FIELD);
            let call_static_obj_a: unsafe extern "C" fn(
                *mut JNIEnv,
                JClass,
                JMethodID,
                *const JValue,
            ) -> JObject = env_fn(env, ENV_CALL_STATIC_OBJECT_METHOD_A);
            let call_obj_a: unsafe extern "C" fn(
                *mut JNIEnv,
                JObject,
                JMethodID,
                *const JValue,
            ) -> JObject = env_fn(env, ENV_CALL_OBJECT_METHOD_A);
            let delete_local_ref: unsafe extern "C" fn(*mut JNIEnv, JObject) =
                env_fn(env, ENV_DELETE_LOCAL_REF);

            if let Some(field_id) = hook.unity_current_activity_field {
                for attempt in 0..25 {
                    let act = get_static_obj_field(env, hook.unity_player_global, field_id);
                    if !clear_exception_if_any(env) && !act.is_null() {
                        // On very first boot, let the Activity window finish attaching before toasting.
                        if attempt > 0 {
                            std::thread::sleep(Duration::from_millis(350));
                        }
                        if let Some(get_app_ctx) = hook.context_get_app_context_method {
                            let app_ctx = call_obj_a(env, act, get_app_ctx, ptr::null());
                            if !clear_exception_if_any(env) && !app_ctx.is_null() {
                                delete_local_ref(env, act);
                                return Some(app_ctx);
                            }
                        }
                        return Some(act);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }

            if let (Some(at_cls), Some(curr_app_mid)) =
                (hook.activity_thread_global, hook.current_application_method)
            {
                let app = call_static_obj_a(env, at_cls, curr_app_mid, ptr::null());
                if !clear_exception_if_any(env) && !app.is_null() {
                    return Some(app);
                }
            }
            None
        }
    }

    fn show_native_android_toast(hook: &NativeToastHook, message: &str) {
        let Ok(c_msg) = CString::new(message) else {
            return;
        };
        unsafe {
            let Some((env, attached_here)) = attach_env(hook.vm) else {
                android_log_write(true, "AttachCurrentThread failed for native Android Toast");
                return;
            };

            let Some(ctx) = acquire_toast_context(env, hook) else {
                android_log_write(true, "Could not acquire Android Context for Toast");
                detach_if_needed(hook.vm, attached_here);
                return;
            };

            let call_static_void_a: unsafe extern "C" fn(
                *mut JNIEnv,
                JClass,
                JMethodID,
                *const JValue,
            ) = env_fn(env, ENV_CALL_STATIC_VOID_METHOD_A);
            let call_static_obj_a: unsafe extern "C" fn(
                *mut JNIEnv,
                JClass,
                JMethodID,
                *const JValue,
            ) -> JObject = env_fn(env, ENV_CALL_STATIC_OBJECT_METHOD_A);
            let call_void_a: unsafe extern "C" fn(
                *mut JNIEnv,
                JObject,
                JMethodID,
                *const JValue,
            ) = env_fn(env, ENV_CALL_VOID_METHOD_A);
            let new_str: unsafe extern "C" fn(*mut JNIEnv, *const c_char) -> JString =
                env_fn(env, ENV_NEW_STRING_UTF);
            let new_global_ref: unsafe extern "C" fn(*mut JNIEnv, JObject) -> JObject =
                env_fn(env, ENV_NEW_GLOBAL_REF);
            let delete_local_ref: unsafe extern "C" fn(*mut JNIEnv, JObject) =
                env_fn(env, ENV_DELETE_LOCAL_REF);
            let delete_global_ref: unsafe extern "C" fn(*mut JNIEnv, JObject) =
                env_fn(env, ENV_DELETE_GLOBAL_REF);

            // Prepare a dedicated Android Looper on this fresh worker thread.
            call_static_void_a(env, hook.looper_class_global, hook.looper_prepare, ptr::null());
            let _ = clear_exception_if_any(env);

            let local_looper =
                call_static_obj_a(env, hook.looper_class_global, hook.looper_my_looper, ptr::null());
            if clear_exception_if_any(env) || local_looper.is_null() {
                delete_local_ref(env, ctx);
                detach_if_needed(hook.vm, attached_here);
                return;
            }
            let global_looper = new_global_ref(env, local_looper);
            delete_local_ref(env, local_looper);

            let jstr = new_str(env, c_msg.as_ptr());
            let mut shown = false;
            if !clear_exception_if_any(env) && !jstr.is_null() {
                let make_args = [
                    JValue::obj(ctx),
                    JValue::obj(jstr),
                    JValue::int(TOAST_LENGTH_LONG),
                ];
                let toast = call_static_obj_a(
                    env,
                    hook.toast_class_global,
                    hook.toast_make_text,
                    make_args.as_ptr(),
                );
                if !clear_exception_if_any(env) && !toast.is_null() {
                    call_void_a(env, toast, hook.toast_show, ptr::null());
                    if !clear_exception_if_any(env) {
                        shown = true;
                    }
                    delete_local_ref(env, toast);
                }
                delete_local_ref(env, jstr);
            }
            delete_local_ref(env, ctx);

            if shown && !global_looper.is_null() {
                // Schedule Looper.quitSafely() from a tiny waiter thread after Toast.LENGTH_LONG finishes
                // so Android 8/9/10's TN.handleShow() and TN.handleHide() complete cleanly on this Looper.
                let vm_usize = hook.vm as usize;
                let looper_usize = global_looper as usize;
                let quit_mid_usize = hook.looper_quit_safely as usize;
                let _ = std::thread::Builder::new()
                    .name("idolfestive-toast-quit".to_string())
                    .spawn(move || {
                        std::thread::sleep(Duration::from_millis(TOAST_LOOPER_KEEPALIVE_MS));
                        let vm_ptr = vm_usize as *mut JavaVM;
                        let looper_ref = looper_usize as JObject;
                        let quit_mid = quit_mid_usize as JMethodID;
                        if let Some((q_env, q_attached)) = attach_env(vm_ptr) {
                            let q_call_void: unsafe extern "C" fn(
                                *mut JNIEnv,
                                JObject,
                                JMethodID,
                                *const JValue,
                            ) = env_fn(q_env, ENV_CALL_VOID_METHOD_A);
                            let q_del_global: unsafe extern "C" fn(*mut JNIEnv, JObject) =
                                env_fn(q_env, ENV_DELETE_GLOBAL_REF);
                            q_call_void(q_env, looper_ref, quit_mid, ptr::null());
                            let _ = clear_exception_if_any(q_env);
                            q_del_global(q_env, looper_ref);
                            detach_if_needed(vm_ptr, q_attached);
                        }
                    });
                call_static_void_a(env, hook.looper_class_global, hook.looper_loop, ptr::null());
                let _ = clear_exception_if_any(env);
            } else if !global_looper.is_null() {
                delete_global_ref(env, global_looper);
            }

            detach_if_needed(hook.vm, attached_here);
        }
    }

    pub unsafe fn release_unity_toast_hook(vm: *mut JavaVM) {
        let Some(backend) = hook_cell().lock().take() else {
            return;
        };
        match backend {
            JniToastBackend::UnityAlert(h) => {
                if vm.is_null() {
                    return;
                }
                unsafe {
                    if let Some((env, attached)) = attach_env(vm) {
                        delete_global_ref_opt(env, Some(h.unity_player_global));
                        detach_if_needed(vm, attached);
                    }
                }
            }
            JniToastBackend::NativeToast(h) => {
                // Closing queue_tx lets the sequential Toast dispatcher exit cleanly;
                // process-lifetime GlobalRefs remain safe while any in-flight Toast finishes.
                let _ = h.queue_tx.lock().take();
            }
        }
    }

    pub fn emit_unity_toast(message: &str) {
        android_log_write(false, &format!("[Toast] {}", message));
        let guard = hook_cell().lock();
        let Some(backend) = guard.as_ref() else {
            return;
        };
        match backend {
            JniToastBackend::UnityAlert(hook) => {
                let Ok(c_msg) = CString::new(message) else {
                    return;
                };
                unsafe {
                    let Some((env, attached_here)) = attach_env(hook.vm) else {
                        android_log_write(true, "AttachCurrentThread failed for Toast");
                        return;
                    };
                    let new_str: unsafe extern "C" fn(*mut JNIEnv, *const c_char) -> JString =
                        env_fn(env, ENV_NEW_STRING_UTF);
                    let call_static_void_a: unsafe extern "C" fn(
                        *mut JNIEnv,
                        JClass,
                        JMethodID,
                        *const JValue,
                    ) = env_fn(env, ENV_CALL_STATIC_VOID_METHOD_A);
                    let delete_local_ref: unsafe extern "C" fn(*mut JNIEnv, JObject) =
                        env_fn(env, ENV_DELETE_LOCAL_REF);

                    let jstr = new_str(env, c_msg.as_ptr());
                    if !clear_exception_if_any(env) && !jstr.is_null() {
                        let args = [JValue::obj(jstr)];
                        call_static_void_a(
                            env,
                            hook.unity_player_global,
                            hook.alert_method,
                            args.as_ptr(),
                        );
                        let _ = clear_exception_if_any(env);
                        delete_local_ref(env, jstr);
                    }
                    detach_if_needed(hook.vm, attached_here);
                }
            }
            JniToastBackend::NativeToast(hook) => {
                if let Some(tx) = hook.queue_tx.lock().as_ref() {
                    let _ = tx.send(message.to_string());
                }
            }
        }
    }

    pub struct AndroidNotifier;

    impl BridgeNotifier for AndroidNotifier {
        fn show_toast(&self, message: &str) {
            emit_unity_toast(message);
        }

        fn log_info(&self, message: &str) {
            android_log_write(false, message);
        }

        fn log_warn(&self, message: &str) {
            android_log_write(true, message);
        }
    }
}
