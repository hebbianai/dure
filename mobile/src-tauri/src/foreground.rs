//! Whether the phone app is currently in the foreground and the device is
//! unlocked (#5012, #5689), plus iOS GCD main-queue dispatch.
//!
//! Timeline/transcript `person_views` gates on strict active foreground
//! (`app_in_front_and_unlocked`), while read-marking commands
//! (`hub_mark_agent_read`, `PersonalCommand::MarkRead`) use
//! `wait_until_active_for_mark` so a background or locked phone refuses
//! immediately whereas a brief iOS `Inactive` foreground transition waits up
//! to 2 seconds before refusing.

/// Foreground state of the phone app for gating read marks (#5689).
/// iOS constructs all three variants; Android and desktop construct a subset.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForegroundState {
    /// Active in the foreground and protected data is unlocked.
    Active,
    /// Transitioning into or out of the foreground (`UIApplicationState::Inactive`)
    /// while unlocked.
    Inactive,
    /// In the background or device locked.
    BackgroundOrLocked,
}

/// How long a read-marking command waits while iOS is transitioning through
/// `UIApplicationState::Inactive` (e.g. returning to the foreground or opening
/// from a notification tap) before refusing.
const INACTIVE_WAIT_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);
const INACTIVE_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// Current foreground state of the app.
pub(crate) async fn foreground_state(app: &tauri::AppHandle) -> ForegroundState {
    let _ = app;
    #[cfg(target_os = "ios")]
    {
        tauri::async_runtime::spawn_blocking(ios_foreground_state)
            .await
            .unwrap_or(ForegroundState::BackgroundOrLocked)
    }
    #[cfg(target_os = "android")]
    {
        if tauri::async_runtime::spawn_blocking(android_in_front_and_unlocked)
            .await
            .unwrap_or(false)
        {
            ForegroundState::Active
        } else {
            ForegroundState::BackgroundOrLocked
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        ForegroundState::Active
    }
}

/// Whether this app is active in the foreground and the device is unlocked.
pub(crate) async fn app_in_front_and_unlocked(app: &tauri::AppHandle) -> bool {
    foreground_state(app).await == ForegroundState::Active
}

/// For read-marking commands (`hub_mark_agent_read`, `PersonalCommand::MarkRead`):
/// refuses immediately when in the background or locked, allows immediately
/// when active, and waits up to [`INACTIVE_WAIT_BUDGET`] while iOS is briefly
/// `Inactive` as the app comes to the front (#5689).
pub(crate) async fn wait_until_active_for_mark(app: &tauri::AppHandle) -> bool {
    wait_for_active_mark(INACTIVE_WAIT_BUDGET, INACTIVE_POLL_INTERVAL, || {
        foreground_state(app)
    })
    .await
}

async fn wait_for_active_mark<F, Fut>(
    budget: std::time::Duration,
    poll_interval: std::time::Duration,
    mut probe: F,
) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ForegroundState>,
{
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        match probe().await {
            ForegroundState::Active => return true,
            ForegroundState::BackgroundOrLocked => return false,
            ForegroundState::Inactive => {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return false;
                }
                let remaining = deadline - now;
                tokio::time::sleep(poll_interval.min(remaining)).await;
            }
        }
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
fn ios_foreground_state() -> ForegroundState {
    use std::sync::mpsc;

    fn read_on_main(mtm: objc2::MainThreadMarker) -> ForegroundState {
        let application = objc2_ui_kit::UIApplication::sharedApplication(mtm);
        if !application.isProtectedDataAvailable() {
            return ForegroundState::BackgroundOrLocked;
        }
        match application.applicationState() {
            objc2_ui_kit::UIApplicationState::Active => ForegroundState::Active,
            objc2_ui_kit::UIApplicationState::Inactive => ForegroundState::Inactive,
            _ => ForegroundState::BackgroundOrLocked,
        }
    }

    if let Some(mtm) = objc2::MainThreadMarker::new() {
        return read_on_main(mtm);
    }

    let (sender, receiver) = mpsc::sync_channel(1);
    run_on_main_queue(move || {
        let state = objc2::MainThreadMarker::new()
            .map_or(ForegroundState::BackgroundOrLocked, read_on_main);
        let _ = sender.send(state);
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(1))
        .unwrap_or(ForegroundState::BackgroundOrLocked)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn background_refuses_immediately_without_waiting() {
        let calls = AtomicUsize::new(0);
        let allowed = tauri::async_runtime::block_on(wait_for_active_mark(
            Duration::from_secs(2),
            Duration::from_millis(50),
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                std::future::ready(ForegroundState::BackgroundOrLocked)
            },
        ));
        assert!(!allowed);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn inactive_then_active_within_budget_allows_mark() {
        let states = [
            ForegroundState::Inactive,
            ForegroundState::Inactive,
            ForegroundState::Active,
        ];
        let index = AtomicUsize::new(0);
        let allowed = tauri::async_runtime::block_on(wait_for_active_mark(
            Duration::from_millis(200),
            Duration::from_millis(5),
            || {
                let i = index.fetch_add(1, Ordering::SeqCst);
                let state = states
                    .get(i)
                    .copied()
                    .unwrap_or(ForegroundState::BackgroundOrLocked);
                std::future::ready(state)
            },
        ));
        assert!(allowed);
        assert_eq!(index.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn inactive_then_background_refuses_early() {
        let states = [
            ForegroundState::Inactive,
            ForegroundState::BackgroundOrLocked,
        ];
        let index = AtomicUsize::new(0);
        let allowed = tauri::async_runtime::block_on(wait_for_active_mark(
            Duration::from_secs(2),
            Duration::from_millis(5),
            || {
                let i = index.fetch_add(1, Ordering::SeqCst);
                let state = states
                    .get(i)
                    .copied()
                    .unwrap_or(ForegroundState::BackgroundOrLocked);
                std::future::ready(state)
            },
        ));
        assert!(!allowed);
        assert_eq!(index.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn inactive_past_budget_refuses_mark() {
        let calls = AtomicUsize::new(0);
        let allowed = tauri::async_runtime::block_on(wait_for_active_mark(
            Duration::from_millis(30),
            Duration::from_millis(10),
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                std::future::ready(ForegroundState::Inactive)
            },
        ));
        assert!(!allowed);
        assert!(calls.load(Ordering::SeqCst) >= 2);
    }
}
