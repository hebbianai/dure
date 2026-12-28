//! Whether the phone app is currently in the foreground and the device is
//! unlocked (#5012).
//!
//! Timeline and transcript reads gate `person_views` on this native check so a
//! read that raced the lock button or app switcher never quiets an unseen
//! answer alert.

/// Whether this app is active in the foreground and the device is unlocked.
pub(crate) async fn app_in_front_and_unlocked(app: &tauri::AppHandle) -> bool {
    #[cfg(target_os = "ios")]
    {
        ios_in_front_and_unlocked(app).await
    }
    #[cfg(target_os = "android")]
    {
        let _ = app;
        tauri::async_runtime::spawn_blocking(android_in_front_and_unlocked)
            .await
            .unwrap_or(false)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = app;
        true
    }
}

#[cfg(target_os = "ios")]
async fn ios_in_front_and_unlocked(app: &tauri::AppHandle) -> bool {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    if app
        .run_on_main_thread(move || {
            let active = objc2::MainThreadMarker::new().is_some_and(|mtm| {
                let application = objc2_ui_kit::UIApplication::sharedApplication(mtm);
                application.applicationState() == objc2_ui_kit::UIApplicationState::Active
                    && application.isProtectedDataAvailable()
            });
            let _ = sender.send(active);
        })
        .is_err()
    {
        return false;
    }
    tauri::async_runtime::spawn_blocking(move || {
        receiver
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap_or(false)
    })
    .await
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
