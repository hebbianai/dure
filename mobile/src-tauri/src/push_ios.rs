//! Adds only the three public UIApplicationDelegate APNs callbacks that Tao
//! does not implement (registration token, registration failure, and silent
//! remote-notification background wakes). Existing delegate methods are never
//! replaced. A future owner of these callbacks must be integrated explicitly
//! instead of being silently overridden.
//!
//! Responses to remote alerts are the one notification-center callback this
//! module owns. The notification plugin's delegate drops every push-triggered
//! response, so [`install_response_delegate`] stands in front of it: a tap on
//! a remote alert goes to `push::open_from_alert`, Allow once and Deny go to
//! `push::answer_from_alert`, a typed reply to `push::reply_from_alert`, and
//! every other callback is forwarded to the plugin unchanged. The notice this
//! module posts when such an answer or reply did not land is its own too,
//! never the plugin's.
//!
//! One remote alert is caught before it shows: the push service's challenge
//! for this phone's push key (#660). In the foreground it goes to
//! [`PushChallenges`] for the sync to sign back, with no banner. Delivered in
//! the background, it keeps the service's fixed setup text.
use crate::push::FailureNotice;
use crate::push_sync::PushChallenges;
use block2::{DynBlock, RcBlock};
use dure_hub_protocol::push::{ApnsEnvironment, ApnsToken};
use objc2::{
    define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel},
    sel, AnyThread, ClassType, DefinedClass, MainThreadMarker,
};
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSDictionary, NSError, NSJSONReadingOptions, NSJSONSerialization,
    NSJSONWritingOptions, NSString,
};
use objc2_ui_kit::{UIApplication, UIBackgroundFetchResult};
use objc2_user_notifications::{
    UNMutableNotificationContent, UNNotification, UNNotificationContent,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSound, UNPushNotificationTrigger,
    UNTextInputNotificationResponse, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::sync::{mpsc, Mutex, OnceLock};
use tauri::Manager;

type Registration = Result<ApnsToken, String>;
static PENDING: Mutex<Option<mpsc::SyncSender<Registration>>> = Mutex::new(None);
static CALLBACKS: OnceLock<Result<(), String>> = OnceLock::new();
static BACKGROUND_CALLBACK: OnceLock<Result<(), String>> = OnceLock::new();
static BACKGROUND_APP: OnceLock<tauri::AppHandle> = OnceLock::new();

extern "C" {
    fn class_addMethod(
        class: *const AnyClass,
        selector: Sel,
        implementation: unsafe extern "C" fn(),
        encoding: *const std::ffi::c_char,
    ) -> bool;
}

fn finish(result: Registration) {
    if let Some(sender) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = sender.send(result);
    }
}

unsafe extern "C" fn registered(_: *mut AnyObject, _: Sel, _: *mut AnyObject, data: *const NSData) {
    let result = data
        .as_ref()
        .ok_or("APNs returned no device token".to_string())
        .and_then(|data| {
            let hex: String = data
                .to_vec()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            ApnsToken::try_from(hex).map_err(str::to_string)
        });
    finish(result);
}

unsafe extern "C" fn failed(_: *mut AnyObject, _: Sel, _: *mut AnyObject, error: *const NSError) {
    let code = error.as_ref().map(|error| error.code()).unwrap_or(0);
    finish(Err(format!("APNs registration failed ({code}). Check network access and the signed app's Push Notifications capability.")));
}

fn install_callbacks(application: &UIApplication) -> Result<(), String> {
    CALLBACKS
        .get_or_init(|| {
            let delegate = unsafe { application.delegate() }
                .ok_or("The application delegate is unavailable")?;
            let object: &AnyObject = (*delegate).as_ref();
            let class = object.class();
            let success = sel!(application:didRegisterForRemoteNotificationsWithDeviceToken:);
            let failure = sel!(application:didFailToRegisterForRemoteNotificationsWithError:);
            if class.instance_method(success).is_some() || class.instance_method(failure).is_some()
            {
                return Err("APNs callbacks already have an owner".into());
            }
            unsafe {
                let success_imp = std::mem::transmute::<
                    unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *const NSData),
                    unsafe extern "C" fn(),
                >(registered);
                let failure_imp = std::mem::transmute::<
                    unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *const NSError),
                    unsafe extern "C" fn(),
                >(failed);
                if !class_addMethod(class, success, success_imp, c"v@:@@".as_ptr())
                    || !class_addMethod(class, failure, failure_imp, c"v@:@@".as_ptr())
                {
                    return Err("Could not install APNs registration callbacks".into());
                }
            }
            Ok(())
        })
        .clone()
}

/// Heap copy of UIKit's `fetchCompletionHandler` block, invoked only on the
/// main queue via [`crate::foreground::run_on_main_queue`].
struct SendFetchBlock(RcBlock<dyn Fn(UIBackgroundFetchResult)>);

// SAFETY: a heap copy of UIKit's completion block; it is only ever invoked on
// the main queue.
unsafe impl Send for SendFetchBlock {}

impl SendFetchBlock {
    fn call(self, result: UIBackgroundFetchResult) {
        self.0.call((result,));
    }
}

/// Ensures UIKit's `fetchCompletionHandler` is called exactly once on the main
/// queue, falling back to `Failed` if the task drops early or panics.
struct FetchCompletion(Option<SendFetchBlock>);

impl FetchCompletion {
    fn new(block: *const DynBlock<dyn Fn(UIBackgroundFetchResult)>) -> Option<Self> {
        // SAFETY: UIKit passes a valid block pointer (or null, guarded here).
        unsafe { block.as_ref() }.map(|block| Self(Some(SendFetchBlock(block.copy()))))
    }

    fn finish(mut self, result: UIBackgroundFetchResult) {
        if let Some(block) = self.0.take() {
            crate::foreground::run_on_main_queue(move || block.call(result));
        }
    }
}

impl Drop for FetchCompletion {
    fn drop(&mut self) {
        if let Some(block) = self.0.take() {
            crate::foreground::run_on_main_queue(move || {
                block.call(UIBackgroundFetchResult::Failed);
            });
        }
    }
}

unsafe extern "C" fn received_remote(
    _: *mut AnyObject,
    _: Sel,
    _: *mut AnyObject,
    user_info: *const NSDictionary,
    completion: *const DynBlock<dyn Fn(UIBackgroundFetchResult)>,
) {
    let hub_id = user_info
        .as_ref()
        .and_then(json_from_dictionary)
        .and_then(|bytes| crate::alert_withdrawal::reconcile_hub_from_payload(&bytes));
    let Some((hub_id, app)) = hub_id.zip(BACKGROUND_APP.get().cloned()) else {
        if let Some(completion) = completion.as_ref() {
            completion.call((UIBackgroundFetchResult::NoData,));
        }
        return;
    };
    let Some(completion) = FetchCompletion::new(completion) else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let outcome = crate::alert_withdrawal::reconcile_background_wake(&app, &hub_id).await;
        let result = match outcome {
            crate::alert_withdrawal::BackgroundWakeOutcome::NewData => {
                UIBackgroundFetchResult::NewData
            }
            crate::alert_withdrawal::BackgroundWakeOutcome::NoData => {
                UIBackgroundFetchResult::NoData
            }
            crate::alert_withdrawal::BackgroundWakeOutcome::Failed => {
                UIBackgroundFetchResult::Failed
            }
        };
        completion.finish(result);
    });
}

/// Installs `application:didReceiveRemoteNotification:fetchCompletionHandler:`
/// on Tao's `AppDelegate` class before `UIApplicationMain` runs so cold
/// background wakes run natively without waiting for a scene or WebView (#5689).
pub fn install_background_push_callback(app: &tauri::AppHandle) -> Result<(), String> {
    let _ = BACKGROUND_APP.set(app.clone());
    BACKGROUND_CALLBACK
        .get_or_init(|| {
            let class =
                AnyClass::get(c"AppDelegate").ok_or("Tao's AppDelegate class is unavailable")?;
            let remote = sel!(application:didReceiveRemoteNotification:fetchCompletionHandler:);
            if class.instance_method(remote).is_some() {
                return Err("Background remote-notification callback already has an owner".into());
            }
            unsafe {
                let imp = std::mem::transmute::<
                    unsafe extern "C" fn(
                        *mut AnyObject,
                        Sel,
                        *mut AnyObject,
                        *const NSDictionary,
                        *const DynBlock<dyn Fn(UIBackgroundFetchResult)>,
                    ),
                    unsafe extern "C" fn(),
                >(received_remote);
                if !class_addMethod(class, remote, imp, c"v@:@@@?".as_ptr()) {
                    return Err("Could not install background remote-notification callback".into());
                }
            }
            Ok(())
        })
        .clone()
}

fn environment() -> Result<ApnsEnvironment, String> {
    let key = NSString::from_str("DurePushEnvironment");
    let value = NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&key)
        .and_then(|value| value.downcast::<NSString>().ok())
        .map(|value| value.to_string());
    match value.as_deref() {
        Some("development") => Ok(ApnsEnvironment::Sandbox),
        Some("production") => Ok(ApnsEnvironment::Production),
        _ => Err("This build has no APNs signing environment".into()),
    }
}

pub async fn register(app: &tauri::AppHandle) -> Result<(ApnsToken, ApnsEnvironment), String> {
    let (sender, receiver) = mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let result = (|| {
            let mtm =
                MainThreadMarker::new().ok_or("APNs registration requires the main thread")?;
            let application = UIApplication::sharedApplication(mtm);
            install_callbacks(&application)?;
            let environment = environment()?;
            let (token_sender, token_receiver) = mpsc::sync_channel(1);
            let mut pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
            if pending.is_some() {
                return Err("APNs registration is already in progress".to_string());
            }
            *pending = Some(token_sender);
            drop(pending);
            application.registerForRemoteNotifications();
            Ok((token_receiver, environment))
        })();
        let _ = sender.send(result);
    })
    .map_err(|_| "Could not schedule APNs registration")?;
    tauri::async_runtime::spawn_blocking(move || {
        let (tokens, environment) = receiver
            .recv()
            .map_err(|_| "APNs registration was interrupted")??;
        match tokens.recv_timeout(std::time::Duration::from_secs(20)) {
            Ok(result) => result.map(|token| (token, environment)),
            Err(_) => {
                PENDING
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                Err("APNs registration timed out. Try again when the phone is online.".into())
            }
        }
    })
    .await
    .map_err(|_| "APNs registration was interrupted")?
}

pub fn unregister(app: &tauri::AppHandle) -> Result<(), String> {
    app.run_on_main_thread(|| {
        if let Some(mtm) = MainThreadMarker::new() {
            UIApplication::sharedApplication(mtm).unregisterForRemoteNotifications();
        }
    })
    .map_err(|_| "Could not disable APNs registration".into())
}

struct Responses {
    app: tauri::AppHandle,
    /// The delegate that was installed first: the notification plugin's.
    previous: Option<Retained<ProtocolObject<dyn UNUserNotificationCenterDelegate>>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class does
    // not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "DurePushResponses"]
    #[ivars = Responses]
    struct PushResponses;

    unsafe impl NSObjectProtocol for PushResponses {}

    unsafe impl UNUserNotificationCenterDelegate for PushResponses {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            center: &UNUserNotificationCenter,
            notification: &UNNotification,
            completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let request = notification.request();
            if is_notice(&request) {
                completion.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound,));
                return;
            }
            // This phone's own challenge is for the sync, not for the person.
            if is_remote(&request)
                && payload(&request.content()).is_some_and(|payload| {
                    self.ivars().app.state::<PushChallenges>().capture(&payload)
                })
            {
                completion.call((UNNotificationPresentationOptions::empty(),));
                return;
            }
            match self.previous(
                sel!(userNotificationCenter:willPresentNotification:withCompletionHandler:),
            ) {
                Some(previous) => previous
                    .userNotificationCenter_willPresentNotification_withCompletionHandler(
                        center,
                        notification,
                        completion,
                    ),
                None => completion.call((UNNotificationPresentationOptions::empty(),)),
            }
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion: &DynBlock<dyn Fn()>,
        ) {
            let request = response.notification().request();
            if !is_remote(&request) && !is_notice(&request) {
                match self.previous(sel!(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:)) {
                    Some(previous) => previous
                        .userNotificationCenter_didReceiveNotificationResponse_withCompletionHandler(
                            center,
                            response,
                            completion,
                        ),
                    None => completion.call(()),
                }
                return;
            }
            let payload = payload(&request.content()).unwrap_or_default();
            let action = response.actionIdentifier();
            let id = action.to_string();
            let app = &self.ivars().app;
            // The system waits for an answer or reply: the handler is called
            // once it landed or failed.
            if let Some(choice) = crate::push::action_choice(&id) {
                let settle = settle(app, Completion(completion.copy()));
                let shown = request.content().body().to_string();
                let category = request.content().categoryIdentifier().to_string();
                crate::push::answer_from_alert(app, &payload, category, shown, choice, settle);
                return;
            }
            if id == crate::push::REPLY_ACTION {
                let text = response
                    .downcast_ref::<UNTextInputNotificationResponse>()
                    .map(|typed| typed.userText().to_string())
                    .unwrap_or_default();
                let settle = settle(app, Completion(completion.copy()));
                let title = request.content().title().to_string();
                crate::push::reply_from_alert(
                    app,
                    &payload,
                    &request.identifier().to_string(),
                    title,
                    text,
                    settle,
                );
                return;
            }
            // SAFETY: a framework constant, valid for the process lifetime.
            if action.isEqualToString(unsafe { UNNotificationDefaultActionIdentifier }) {
                crate::push::open_from_alert(app, &payload, is_notice(&request));
            }
            completion.call(());
        }
    }
);

impl PushResponses {
    fn previous(
        &self,
        selector: Sel,
    ) -> Option<&ProtocolObject<dyn UNUserNotificationCenterDelegate>> {
        self.ivars()
            .previous
            .as_deref()
            .filter(|previous| previous.respondsToSelector(selector))
    }
}

/// A completion handler kept past its callback, until an answer settles.
struct Completion(RcBlock<dyn Fn()>);

// SAFETY: a heap copy of the system's completion block, which may be called
// from any thread; it is only ever called on the main thread here.
unsafe impl Send for Completion {}

impl Completion {
    /// Taking `self` moves the whole wrapper into a closure, not its block.
    fn finish(self) {
        self.0.call(());
    }
}

/// Ends the system's wait for an alert action, on the main queue, after
/// telling the person when the answer or reply did not land. Uses libSystem's
/// GCD main queue (`foreground::run_on_main_queue`) rather than Tao's
/// `run_on_main_thread` so actions fired while suspended without an active
/// scene still complete reliably (#5689).
fn settle(
    _app: &tauri::AppHandle,
    completion: Completion,
) -> impl FnOnce(Option<FailureNotice>) + Send + 'static {
    move |notice| {
        crate::foreground::run_on_main_queue(move || {
            if let Some(notice) = notice {
                post_notice(&notice);
            }
            completion.finish();
        });
    }
}

/// The notices this module posts carry this identifier prefix; their
/// callbacks are this module's, never the plugin's, which knows nothing of them.
const NOTICE_PREFIX: &str = "dure.notice.";

fn is_notice(request: &UNNotificationRequest) -> bool {
    request.identifier().to_string().starts_with(NOTICE_PREFIX)
}

/// Whether APNs delivered it, rather than this app posting it.
fn is_remote(request: &UNNotificationRequest) -> bool {
    request
        .trigger()
        .is_some_and(|trigger| trigger.isKindOfClass(UNPushNotificationTrigger::class()))
}

/// Tells the person an answer from an alert did not land. A tap opens what a
/// tap on the alert would ([`FailureNotice::user_info`]).
fn post_notice(notice: &FailureNotice) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str("Dure"));
    content.setBody(&NSString::from_str(&notice.body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    if let Ok(bytes) = serde_json::to_vec(&notice.user_info()) {
        let data = NSData::with_bytes(&bytes);
        let object = NSJSONSerialization::JSONObjectWithData_options_error(
            &data,
            NSJSONReadingOptions::empty(),
        );
        if let Some(info) = object
            .ok()
            .and_then(|object| object.downcast::<NSDictionary>().ok())
        {
            // SAFETY: a property list of strings, as `userInfo` requires.
            unsafe { content.setUserInfo(&info) };
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&format!("{NOTICE_PREFIX}{stamp}")),
        &content,
        None,
    );
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, None);
}

/// The alert's payload as the relay sent it: APNs hands it over as `userInfo`.
fn payload(content: &UNNotificationContent) -> Option<Vec<u8>> {
    let info = content.userInfo();
    json_from_dictionary(&info)
}

fn json_from_dictionary(info: &NSDictionary) -> Option<Vec<u8>> {
    let object: &AnyObject = info;
    // SAFETY: `isValidJSONObject` is asked first, so serializing cannot raise.
    unsafe {
        if !NSJSONSerialization::isValidJSONObject(object) {
            return None;
        }
        NSJSONSerialization::dataWithJSONObject_options_error(object, NSJSONWritingOptions::empty())
            .ok()
            .map(|data| data.to_vec())
    }
}

static RESPONSES: OnceLock<Result<(), String>> = OnceLock::new();

/// Puts [`PushResponses`] in front of the notification plugin's delegate.
/// Runs right after `tauri::Builder::build()` (after `tauri_plugin_notification`
/// installed its delegate and before `UIApplicationMain`), so lock-screen alert
/// actions and taps are never dropped even if a cold background wake launched
/// the process before any `UIScene` connected (#5689).
pub fn install_response_delegate(app: &tauri::AppHandle) -> Result<(), String> {
    RESPONSES
        .get_or_init(|| {
            MainThreadMarker::new().ok_or("Notification responses require the main thread")?;
            let center = UNUserNotificationCenter::currentNotificationCenter();
            let this = PushResponses::alloc().set_ivars(Responses {
                app: app.clone(),
                previous: center.delegate(),
            });
            // SAFETY: NSObject's designated initializer.
            let responses: Retained<PushResponses> = unsafe { msg_send![super(this), init] };
            center.setDelegate(Some(ProtocolObject::from_ref(&*responses)));
            // The center holds its delegate weakly; this one lives as long as the app.
            let _ = Retained::into_raw(responses);
            Ok(())
        })
        .clone()
}

/// Lists remote alerts currently shown in Notification Center, skipping local
/// alerts and our own failure notices (`dure.notice.*`).
pub async fn delivered_remote_alerts() -> Vec<crate::alert_withdrawal::DeliveredAlert> {
    let (sender, receiver) = mpsc::sync_channel(1);
    {
        let sender = Mutex::new(Some(sender));
        let block = RcBlock::new(
            move |notifications: std::ptr::NonNull<NSArray<UNNotification>>| {
                // SAFETY: iOS passes a valid non-null `NSArray<UNNotification>` to
                // the completion handler.
                let list = unsafe { notifications.as_ref() };
                let items = list
                    .to_vec()
                    .into_iter()
                    .filter_map(|notification| {
                        let request = notification.request();
                        if !is_remote(&request) || is_notice(&request) {
                            return None;
                        }
                        let identifier = request.identifier().to_string();
                        let payload = payload(&request.content())?;
                        let seconds = notification.date().timeIntervalSince1970();
                        let delivered_at_ms = (seconds.is_finite() && seconds >= 0.0)
                            .then(|| (seconds * 1000.0).ceil() as i64);
                        Some(crate::alert_withdrawal::DeliveredAlert {
                            identifier,
                            payload,
                            delivered_at_ms,
                        })
                    })
                    .collect::<Vec<_>>();
                if let Some(sender) = sender.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = sender.send(items);
                }
            },
        );
        UNUserNotificationCenter::currentNotificationCenter()
            .getDeliveredNotificationsWithCompletionHandler(&block);
    }
    tauri::async_runtime::spawn_blocking(move || {
        receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

fn remove_delivered_alerts_inner(identifiers: &[String]) -> bool {
    let ids: Vec<Retained<NSString>> = identifiers
        .iter()
        .filter(|id| !id.is_empty() && !id.starts_with(NOTICE_PREFIX))
        .map(|id| NSString::from_str(id))
        .collect();
    if ids.is_empty() {
        return false;
    }
    let array = NSArray::from_retained_slice(&ids);
    UNUserNotificationCenter::currentNotificationCenter()
        .removeDeliveredNotificationsWithIdentifiers(&array);
    true
}

/// Removes previously delivered remote alerts by their Notification Center
/// identifiers, never touching our local failure notices (`dure.notice.*`).
pub fn remove_delivered_alerts(identifiers: &[String]) {
    let _ = remove_delivered_alerts_inner(identifiers);
}

/// Like [`remove_delivered_alerts`], followed by one barrier
/// `getDeliveredNotificationsWithCompletionHandler:` round-trip (up to 1 s) so
/// Notification Center processes the removal before a lock-screen alert action
/// invokes iOS's completion handler and lets iOS suspend the app.
pub async fn remove_delivered_alerts_and_wait(identifiers: &[String]) {
    if !remove_delivered_alerts_inner(identifiers) {
        return;
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    {
        let sender = Mutex::new(Some(sender));
        let block = RcBlock::new(
            move |_notifications: std::ptr::NonNull<NSArray<UNNotification>>| {
                if let Some(sender) = sender.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = sender.send(());
                }
            },
        );
        UNUserNotificationCenter::currentNotificationCenter()
            .getDeliveredNotificationsWithCompletionHandler(&block);
    }
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let _ = receiver.recv_timeout(std::time::Duration::from_secs(1));
    })
    .await;
}
