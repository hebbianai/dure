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
use crate::notification_activation::{activation_for, next_activation_id, record_activation};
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
use std::path::Path;
use std::time::Duration;

const ACTIVATION_IDENTIFIER_PREFIX: &str = "dure-target-v2:";
/// What builds that routed panes only wrote; a notification they delivered
/// may still be clicked, and opens its pane.
const PANE_IDENTIFIER_PREFIX: &str = "dure-pane-v1:";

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
    activation_for(Some(&activation_id), &target).ok()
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
    use crate::desktop_notification::{NotificationConversationTarget, NotificationWorkPlace};
    use crate::notification_activation::fixtures::*;
    use crate::notification_activation::MAX_ROUTE_FIELD_BYTES;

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
