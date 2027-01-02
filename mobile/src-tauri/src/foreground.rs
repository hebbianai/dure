//! Whether the phone app is currently in the foreground and the device is
//! unlocked (#5012, #5689), plus iOS GCD main-queue dispatch.
//!
//! Timeline/transcript `person_views` and read-marking commands
//! (`hub_mark_agent_read`, `PersonalCommand::MarkRead`) gate on this native
//! check so a background launch or lock-button race never quiets an unseen
//! alert or clears unread state.

/// Whether this app is active in the foreground and the device is unlocked.
pub(crate) async fn app_in_front_and_unlocked(app: &tauri::AppHandle) -> bool {
    let _ = app;
    #[cfg(target_os = "ios")]
    {
        tauri::async_runtime::spawn_blocking(ios_in_front_and_unlocked)
            .await
            .unwrap_or(false)
    }
    #[cfg(target_os = "android")]
    {
        tauri::async_runtime::spawn_blocking(android_in_front_and_unlocked)
            .await
            .unwrap_or(false)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        true
    }
}

/// Dispatches `work` onto libSystem's GCD main queue rather than through tao's
/// `run_on_main_thread`: tao's observer runs only in `kCFRunLoopDefaultMode`
/// and would stall while the user scrolls WKWebView (`UITrackingRunLoopMode`)
/// or during a background launch without an active scene, whereas the GCD main
/// queue drains in common modes.
#[cfg(target_os = "ios")]
pub(crate) fn run_on_main_queue<F: FnOnce() + Send + 'static>(work: F) {
    use std::ffi::c_void;

    #[repr(C)]
    struct DispatchQueue {
        _private: [u8; 0],
    }
    extern "C" {
        static _dispatch_main_q: DispatchQueue;
        fn dispatch_async_f(
            queue: *const DispatchQueue,
            context: *mut c_void,
            work: unsafe extern "C" fn(*mut c_void),
        );
    }
    unsafe extern "C" fn run<F: FnOnce()>(context: *mut c_void) {
        // SAFETY: `context` came from `Box::into_raw` below and runs once.
        let work = unsafe { Box::from_raw(context.cast::<F>()) };
        work();
    }

    let context = Box::into_raw(Box::new(work)).cast::<c_void>();
    // SAFETY: `_dispatch_main_q` is libSystem's process-lifetime main queue,
    // and `run` reclaims `context` when executed.
    unsafe {
        dispatch_async_f(std::ptr::addr_of!(_dispatch_main_q), context, run::<F>);
    }
}

#[cfg(target_os = "ios")]
fn ios_in_front_and_unlocked() -> bool {
    use std::sync::mpsc;

    fn read_on_main(mtm: objc2::MainThreadMarker) -> bool {
        let application = objc2_ui_kit::UIApplication::sharedApplication(mtm);
        application.applicationState() == objc2_ui_kit::UIApplicationState::Active
            && application.isProtectedDataAvailable()
    }

    if let Some(mtm) = objc2::MainThreadMarker::new() {
        return read_on_main(mtm);
    }

    let (sender, receiver) = mpsc::sync_channel(1);
    run_on_main_queue(move || {
        let active = objc2::MainThreadMarker::new().is_some_and(read_on_main);
        let _ = sender.send(active);
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(1))
        .unwrap_or(false)
}

#[cfg(target_os = "android")]
fn android_in_front_and_unlocked() -> bool {
    use jni::errors::Error as JniError;
    use jni::objects::{JObject, JValue};
    use jni::{JNIEnv, JavaVM};

    /// `ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND`.
    const IMPORTANCE_FOREGROUND: i32 = 100;
    const LOCAL_REFERENCES: i32 = 32;

    fn query(env: &mut JNIEnv, context: &JObject) -> Result<bool, JniError> {
        let power_name = env.new_string("power")?;
        let power = env
            .call_method(
                context,
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&power_name)],
            )?
            .l()?;
        if power.is_null() {
            return Ok(false);
        }
        let interactive = env.call_method(&power, "isInteractive", "()Z", &[])?.z()?;
        if !interactive {
            return Ok(false);
        }

        let keyguard_name = env.new_string("keyguard")?;
        let keyguard = env
            .call_method(
                context,
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&keyguard_name)],
            )?
            .l()?;
        if keyguard.is_null() {
            return Ok(false);
        }
        let locked = env
            .call_method(&keyguard, "isKeyguardLocked", "()Z", &[])?
            .z()?;
        if locked {
            return Ok(false);
        }

        let info = env.new_object(
            "android/app/ActivityManager$RunningAppProcessInfo",
            "()V",
            &[],
        )?;
        env.call_static_method(
            "android/app/ActivityManager",
            "getMyMemoryState",
            "(Landroid/app/ActivityManager$RunningAppProcessInfo;)V",
            &[JValue::Object(&info)],
        )?;
        let importance = env.get_field(&info, "importance", "I")?.i()?;
        Ok(importance == IMPORTANCE_FOREGROUND)
    }

    let android = ndk_context::android_context();
    // SAFETY: the process's JavaVM, set once at app start and valid for its lifetime.
    let Ok(vm) = (unsafe { JavaVM::from_raw(android.vm().cast()) }) else {
        return false;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return false;
    };
    // SAFETY: a global reference to the app's context, held as long as the VM.
    let context = unsafe { JObject::from_raw(android.context().cast()) };
    match env.with_local_frame(LOCAL_REFERENCES, |env| query(env, &context)) {
        Ok(active) => active,
        Err(_) => {
            let _ = env.exception_clear();
            false
        }
    }
}
