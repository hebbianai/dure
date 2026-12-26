//! Bundled Dure's public UserNotifications sender and click delegate.
//!
//! The request identifier carries a bounded, versioned route: a pane, or a
//! team message. macOS gives that identifier back even when clicking the
//! notification launches a fresh process, so the route does not depend on a
//! renderer listener already being alive. The delegate journals it in a
//! bounded in-process queue; a Tauri event is only a wake-up hint and the take
//! command remains authoritative.

use crate::desktop_notification::{
    native_notification_sound, NativeNotificationSound, NotificationActivation,
    NotificationPaneTarget, NotificationTarget,
};
use base64::Engine as _;
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, MainThreadOnly};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSString,
};
use objc2_user_notifications::{
    UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSound,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::Emitter;

const ACTIVATION_IDENTIFIER_PREFIX: &str = "dure-target-v2:";
/// What builds that routed panes only wrote; a notification they delivered
/// may still be clicked, and opens its pane.
const PANE_IDENTIFIER_PREFIX: &str = "dure-pane-v1:";
const ACTIVATION_EVENT: &str = "notification:activation-available";
const MAX_ACTIVATIONS: usize = 64;
const MAX_ROUTE_FIELD_BYTES: usize = 512;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivationEnvelope {
    activation_id: String,
    target: NotificationTarget,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaneActivationEnvelope {
    activation_id: String,
    pane_target: NotificationPaneTarget,
}

#[derive(Default)]
struct ActivationQueue {
    order: VecDeque<NotificationActivation>,
    ids: HashSet<String>,
}

impl ActivationQueue {
    fn push(&mut self, activation: NotificationActivation) -> bool {
        if self.ids.contains(&activation.activation_id) {
            return false;
        }
        self.ids.insert(activation.activation_id.clone());
        self.order.push_back(activation);
        while self.order.len() > MAX_ACTIVATIONS {
            if let Some(retired) = self.order.pop_front() {
                self.ids.remove(&retired.activation_id);
            }
        }
        true
    }

    /// The oldest activation `window_label` opens: one for it, or one any
    /// window can open whose own window is `gone` (closed, or not there after
    /// a fresh launch), rather than leave it unopened. A pane waits for its
    /// window, which may open again.
    fn pop_for_window(
        &mut self,
        window_label: &str,
        gone: impl Fn(&str) -> bool,
    ) -> Option<NotificationActivation> {
        let index = self.order.iter().position(|activation| {
            let owner = owner_of(activation);
            owner == window_label || (activation.target.any_window_opens() && gone(owner))
        })?;
        let activation = self.order.remove(index)?;
        self.ids.remove(&activation.activation_id);
        Some(activation)
    }
}

/// The window that opens an activation.
fn owner_of(activation: &NotificationActivation) -> &str {
    activation
        .target
        .window_label()
        .unwrap_or(crate::full_window::MAIN_WINDOW_LABEL)
}

fn activation_queue() -> &'static Mutex<ActivationQueue> {
    static QUEUE: OnceLock<Mutex<ActivationQueue>> = OnceLock::new();
    QUEUE.get_or_init(|| Mutex::new(ActivationQueue::default()))
}

fn app_handle() -> &'static OnceLock<tauri::AppHandle> {
    static APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();
    &APP_HANDLE
}

fn next_activation_id(event_id: Option<&str>) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    event_id.map(str::to_owned).unwrap_or_else(|| {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("local:{}:{millis}:{sequence}", std::process::id())
    })
}

fn valid_route_field(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ROUTE_FIELD_BYTES && !value.contains('\0')
}

/// Whether every word of a route is within its bounds.
fn valid_route(target: &NotificationTarget) -> bool {
    target
        .route_words()
        .iter()
        .all(|word| valid_route_field(word))
        && target.window_label().is_none_or(valid_route_field)
}

pub(crate) fn activation_for(
    event_id: Option<&str>,
    target: &NotificationTarget,
) -> Result<NotificationActivation, String> {
    if !valid_route(target) {
        return Err("notification route is empty or too long".to_string());
    }
    let activation_id = next_activation_id(event_id);
    if !valid_route_field(&activation_id) {
        return Err("notification activation id is empty or too long".to_string());
    }
    Ok(NotificationActivation {
        activation_id,
        target: target.clone(),
    })
}

pub(crate) fn encode_activation_identifier(
    event_id: Option<&str>,
    target: &NotificationTarget,
) -> Result<String, String> {
    let activation = activation_for(event_id, target)?;
    let envelope = ActivationEnvelope {
        activation_id: activation.activation_id,
        target: activation.target,
    };
    let bytes = serde_json::to_vec(&envelope).map_err(|error| error.to_string())?;
    Ok(format!(
        "{ACTIVATION_IDENTIFIER_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    ))
}

pub(crate) fn decode_activation_identifier(identifier: &str) -> Option<NotificationActivation> {
    let decoded = |encoded: &str| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .ok()
    };
    let (activation_id, target) = if let Some(encoded) =
        identifier.strip_prefix(ACTIVATION_IDENTIFIER_PREFIX)
    {
        let envelope: ActivationEnvelope = serde_json::from_slice(&decoded(encoded)?).ok()?;
        (envelope.activation_id, envelope.target)
    } else {
        let encoded = identifier.strip_prefix(PANE_IDENTIFIER_PREFIX)?;
        let envelope: PaneActivationEnvelope = serde_json::from_slice(&decoded(encoded)?).ok()?;
        (
            envelope.activation_id,
            NotificationTarget::Pane(envelope.pane_target),
        )
    };
    if !valid_route_field(&activation_id) || !valid_route(&target) {
        return None;
    }
    Some(NotificationActivation {
        activation_id,
        target,
    })
}

/// Whether no window of `label` is open now. Without the app, nothing is
/// known to be gone.
fn window_gone(label: &str) -> bool {
    use tauri::Manager;
    app_handle()
        .get()
        .is_some_and(|app| app.get_webview_window(label).is_none())
}

pub(crate) fn record_activation(activation: NotificationActivation) {
    let owner = owner_of(&activation).to_string();
    let any_window = activation.target.any_window_opens();
    let queued = activation_queue()
        .lock()
        .map(|mut queue| queue.push(activation))
        .unwrap_or(false);
    if queued {
        if let Some(app) = app_handle().get() {
            // Its window is gone: every window hears of it, and the first that
            // asks opens it.
            let _ = if any_window && window_gone(&owner) {
                app.emit(ACTIVATION_EVENT, ())
            } else {
                app.emit_to(owner, ACTIVATION_EVENT, ())
            };
        }
    }
}

fn record_response(response: &UNNotificationResponse) {
    let identifier = response.notification().request().identifier().to_string();
    let Some(activation) = decode_activation_identifier(&identifier) else {
        return;
    };
    record_activation(activation);
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop impl.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ()]
    struct DureNotificationCenterDelegate;

    // SAFETY: NSObjectProtocol has no additional invariants.
    unsafe impl NSObjectProtocol for DureNotificationCenterDelegate {}

    // SAFETY: The Objective-C method signature matches UNUserNotificationCenterDelegate.
    unsafe impl UNUserNotificationCenterDelegate for DureNotificationCenterDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present_notification(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion_handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion_handler.call(
                (UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound,),
            );
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive_response(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion_handler: &DynBlock<dyn Fn()>,
        ) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                record_response(response);
            }));
            completion_handler.call(());
        }
    }
);

impl DureNotificationCenterDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: This invokes NSObject's correctly typed init implementation.
        unsafe { msg_send![super(this), init] }
    }
}

pub(crate) fn native_bundle_identifier() -> Option<String> {
    NSBundle::mainBundle()
        .bundleIdentifier()
        .map(|identifier| identifier.to_string())
        .filter(|identifier| !identifier.is_empty())
}

pub fn install_delegate() -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    if !should_install_delegate(
        &executable,
        native_bundle_identifier().is_some(),
    ) {
        return Ok(());
    }
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| "notification delegate must be installed on the main thread".to_string())?;
    let delegate = DureNotificationCenterDelegate::new(mtm);
    UNUserNotificationCenter::currentNotificationCenter()
        .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center's delegate property is weak. Dure owns this one delegate for
    // the process lifetime, so intentionally retain it until process exit.
    let _ = Retained::into_raw(delegate);
    Ok(())
}

fn should_install_delegate(executable: &Path, main_bundle_has_identifier: bool) -> bool {
    main_bundle_has_identifier && is_bundled_app_executable(executable)
}

pub(crate) fn is_bundled_app_executable(path: &Path) -> bool {
    let Some(macos) = path.parent() else {
        return false;
    };
    let Some(contents) = macos.parent() else {
        return false;
    };
    let Some(bundle) = contents.parent() else {
        return false;
    };
    macos.file_name().is_some_and(|name| name == "MacOS")
        && contents
            .file_name()
            .is_some_and(|name| name == "Contents")
        && bundle.extension().is_some_and(|extension| extension == "app")
}

pub fn register_app_handle(app: &tauri::AppHandle) {
    let _ = app_handle().set(app.clone());
}

pub fn take_activation(window_label: &str) -> Option<NotificationActivation> {
    activation_queue()
        .lock()
        .ok()
        .and_then(|mut queue| queue.pop_for_window(window_label, window_gone))
}

/// Clear only notifications owned by the current bundle identity. The signed
/// notification-click QA app has a dedicated identity, so this never removes
/// the user's production Dure notifications.
pub fn clear_all() {
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.removeAllPendingNotificationRequests();
    center.removeAllDeliveredNotifications();
}

pub fn dispatch(
    title: &str,
    body: &str,
    sound: Option<&str>,
    event_id: Option<&str>,
    target: Option<&NotificationTarget>,
) -> Result<(), String> {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    match native_notification_sound(sound) {
        NativeNotificationSound::Silent => {}
        NativeNotificationSound::Default => {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        NativeNotificationSound::Named(name) => {
            content.setSound(Some(&UNNotificationSound::soundNamed(&NSString::from_str(
                name,
            ))));
        }
    }

    let identifier = match target {
        Some(target) => encode_activation_identifier(event_id, target)?,
        None => next_activation_id(event_id),
    };
    // Remembered before it goes, so a withdrawal that comes while macOS adds
    // it still finds it. One asked back already never goes.
    if let Some(event_id) = event_id {
        if !crate::notification_withdrawal::remember_delivered(event_id, identifier.clone()) {
            return Ok(());
        }
    }
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&identifier),
        &content,
        None,
    );
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let handler = RcBlock::new(move |error: *mut NSError| {
        let result = if error.is_null() {
            Ok(())
        } else {
            // SAFETY: UserNotifications owns NSError for the callback duration.
            Err(unsafe { error.as_ref() }
                .map(|error| error.localizedDescription().to_string())
                .unwrap_or_else(|| "macOS rejected the notification request".to_string()))
        };
        let _ = sender.send(result);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, Some(&handler));
    let result = receiver
        .recv_timeout(Duration::from_secs(2))
        .map_err(|error| format!("notification dispatch timed out: {error}"))?;
    // A withdrawal while macOS was adding it found nothing to remove yet.
    if let (Ok(()), Some(event_id)) = (&result, event_id) {
        if !crate::notification_withdrawal::still_delivered(event_id, &identifier) {
            withdraw(std::slice::from_ref(&identifier));
        }
    }
    result
}

/// How macOS names a notification this app delivered: its request
/// identifier, which this app chooses before it goes.
pub(crate) type Delivered = String;

/// Takes these requests off the notification list, delivered or pending.
pub fn withdraw(identifiers: &[Delivered]) {
    let identifiers: Vec<Retained<NSString>> = identifiers
        .iter()
        .map(|identifier| NSString::from_str(identifier))
        .collect();
    let identifiers = NSArray::from_retained_slice(&identifiers);
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.removeDeliveredNotificationsWithIdentifiers(&identifiers);
    center.removePendingNotificationRequestsWithIdentifiers(&identifiers);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_notification::{
        NotificationConversationTarget, NotificationWorkPlace, NotificationWorkTarget,
    };

    fn pane() -> NotificationPaneTarget {
        NotificationPaneTarget {
            window_label: Some("main".to_string()),
            desktop_id: "desktop-b".to_string(),
            panel_id: "agent:codex".to_string(),
            work: None,
            agent: None,
        }
    }

    /// An agent's message alert for its pane, with the Work conversation the
    /// message is kept in beside it (#3105).
    fn kept_message() -> NotificationTarget {
        NotificationTarget::Pane(NotificationPaneTarget {
            work: Some(NotificationWorkPlace {
                organization: "org-personal".to_string(),
                conversation: "cnv-agent".to_string(),
            }),
            ..pane()
        })
    }

    fn target() -> NotificationTarget {
        NotificationTarget::Pane(pane())
    }

    fn message(window_label: Option<&str>) -> NotificationTarget {
        NotificationTarget::Conversation(NotificationConversationTarget {
            window_label: window_label.map(str::to_owned),
            organization: "org-harbor".to_string(),
            conversation: "cnv-plans".to_string(),
            seq: 12,
            thread: Some(9),
        })
    }

    fn work(window_label: Option<&str>) -> NotificationTarget {
        NotificationTarget::Work(NotificationWorkTarget {
            window_label: window_label.map(str::to_owned),
            place: Some(NotificationWorkPlace {
                organization: "org-personal".to_string(),
                conversation: "cnv-agent".to_string(),
            }),
            agent: None,
        })
    }

    fn activation(id: &str, target: NotificationTarget) -> NotificationActivation {
        NotificationActivation {
            activation_id: id.to_string(),
            target,
        }
    }

    #[test]
    fn activation_identifier_round_trips_exact_route() {
        for route in [
            target(),
            message(Some("win-1-0")),
            message(None),
            kept_message(),
            work(Some("main")),
            work(None),
        ] {
            let identifier =
                encode_activation_identifier(Some("hmux:turn:9"), &route).expect("encode");
            assert!(identifier.starts_with(ACTIVATION_IDENTIFIER_PREFIX));
            assert_eq!(
                decode_activation_identifier(&identifier),
                Some(activation("hmux:turn:9", route))
            );
        }
    }

    #[test]
    fn a_pane_identifier_an_older_build_wrote_still_opens_its_pane() {
        let written = serde_json::json!({
            "activationId": "hmux:turn:9",
            "paneTarget": { "windowLabel": "main", "desktopId": "desktop-b", "panelId": "agent:codex" },
        });
        let identifier = format!(
            "{PANE_IDENTIFIER_PREFIX}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&written).expect("json"))
        );
        assert_eq!(
            decode_activation_identifier(&identifier),
            Some(activation("hmux:turn:9", target()))
        );
    }

    #[test]
    fn activation_identifier_rejects_foreign_and_oversized_routes() {
        assert_eq!(decode_activation_identifier("foreign:notification"), None);
        let oversized = NotificationTarget::Pane(NotificationPaneTarget {
            desktop_id: "d".repeat(MAX_ROUTE_FIELD_BYTES + 1),
            ..pane()
        });
        assert!(encode_activation_identifier(Some("event"), &oversized).is_err());
        let NotificationTarget::Conversation(conversation) = message(None) else {
            unreachable!()
        };
        let empty = NotificationTarget::Conversation(NotificationConversationTarget {
            organization: String::new(),
            ..conversation
        });
        assert!(encode_activation_identifier(Some("event"), &empty).is_err());
        let NotificationTarget::Pane(kept) = kept_message() else {
            unreachable!()
        };
        let oversized_work = NotificationTarget::Pane(NotificationPaneTarget {
            work: Some(NotificationWorkPlace {
                organization: "o".repeat(MAX_ROUTE_FIELD_BYTES + 1),
                conversation: "cnv-agent".to_string(),
            }),
            ..kept
        });
        assert!(encode_activation_identifier(Some("event"), &oversized_work).is_err());
        let oversized_event = "e".repeat(MAX_ROUTE_FIELD_BYTES + 1);
        assert!(encode_activation_identifier(Some(&oversized_event), &target()).is_err());
    }

    #[test]
    fn activation_queue_is_bounded_and_deduplicated() {
        let mut queue = ActivationQueue::default();
        assert!(queue.push(activation("same", target())));
        assert!(!queue.push(activation("same", target())));
        for index in 0..=MAX_ACTIVATIONS {
            assert!(queue.push(activation(&format!("event-{index}"), target())));
        }
        assert_eq!(queue.order.len(), MAX_ACTIVATIONS);
        assert!(!queue.ids.contains("same"));
    }

    #[test]
    fn activation_queue_is_consumed_only_by_the_exact_window() {
        let mut queue = ActivationQueue::default();
        queue.push(activation(
            "target-window",
            NotificationTarget::Pane(NotificationPaneTarget {
                window_label: Some("win-notification-click-target".to_string()),
                ..pane()
            }),
        ));

        let open = |_: &str| false;
        assert!(queue.pop_for_window("main", open).is_none());
        assert_eq!(
            queue
                .pop_for_window("win-notification-click-target", open)
                .map(|activation| activation.activation_id),
            Some("target-window".to_string())
        );
    }

    #[test]
    fn an_activation_whose_window_is_gone_is_opened_by_the_window_that_asks() {
        let mut queue = ActivationQueue::default();
        // Sent by a torn-out window that has since closed, and one for main
        // while main is closed.
        queue.push(activation("closed-window", message(Some("win-1-0"))));
        queue.push(activation("main-closed", message(None)));
        let gone = |label: &str| label == "win-1-0" || label == "main";
        assert_eq!(
            queue
                .pop_for_window("win-2-0", gone)
                .map(|activation| activation.activation_id),
            Some("closed-window".to_string())
        );
        assert_eq!(
            queue
                .pop_for_window("win-2-0", gone)
                .map(|activation| activation.activation_id),
            Some("main-closed".to_string())
        );
        assert!(queue.pop_for_window("win-2-0", gone).is_none());
    }

    #[test]
    fn a_pane_waits_for_its_own_window_also_while_it_is_gone() {
        let mut queue = ActivationQueue::default();
        // An agent's alert for a pane in main, clicked while main is closed.
        queue.push(activation("agent-turn", target()));
        let main_closed = |label: &str| label == "main";
        assert!(queue.pop_for_window("win-2-0", main_closed).is_none());
        assert_eq!(
            queue
                .pop_for_window("main", |_| false)
                .map(|activation| activation.activation_id),
            Some("agent-turn".to_string())
        );
    }

    #[test]
    fn notification_delegate_requires_a_real_app_bundle_executable() {
        let bundled = Path::new("/Applications/Dure.app/Contents/MacOS/dure");
        assert!(should_install_delegate(bundled, true));
        assert!(!should_install_delegate(bundled, false));
        assert!(!should_install_delegate(
            Path::new("/tmp/target/debug/dure"),
            true,
        ));
        assert!(!should_install_delegate(
            Path::new("/tmp/Contents/debug/dure"),
            true,
        ));
    }
}
