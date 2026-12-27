//! Native desktop notification adapter.
//!
//! The renderer owns notification preferences and attention policy. This module
//! only reports the OS authorization state and returns an honest receipt for one
//! dispatch attempt. In macOS development builds the executable is not the
//! installed app bundle, so it targets the stable Dure bundle identity instead
//! of leaking notifications through Terminal or System Events. macOS owns the
//! Temporary/Persistent display duration; this adapter only reports that style.

use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
#[cfg(target_os = "macos")]
use std::path::Path;
use std::sync::{Mutex, OnceLock};

pub(crate) const DURE_BUNDLE_IDENTIFIER: &str = "io.hebbian.ade";
pub(crate) const SYSTEM_DEFAULT_SOUND_MARKER: &str = "__dure_system_default__";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeNotificationSound<'a> {
    Silent,
    Default,
    // Windows uses its default toast sound for named macOS sounds, so the name
    // is read only on macOS and Linux.
    #[cfg_attr(windows, allow(dead_code))]
    Named(&'a str),
}

pub(crate) fn native_notification_sound(sound: Option<&str>) -> NativeNotificationSound<'_> {
    match sound.filter(|value| !value.is_empty()) {
        None => NativeNotificationSound::Silent,
        Some(SYSTEM_DEFAULT_SOUND_MARKER) => NativeNotificationSound::Default,
        Some(name) => NativeNotificationSound::Named(name),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
// Only macOS queries an OS permission state other than Authorized; Linux still
// constructs Unknown in notification_click_qa, whereas Windows does not build it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum NotificationAuthorization {
    Authorized,
    Denied,
    NotDetermined,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationSender {
    DureApp,
    DureInstalledBridge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
// Only macOS says how a notification is presented.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum NotificationPresentation {
    Temporary,
    Persistent,
    Disabled,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NativeNotificationSettings {
    authorization: NotificationAuthorization,
    presentation: NotificationPresentation,
}

impl NativeNotificationSettings {
    #[cfg(target_os = "macos")]
    const UNKNOWN: Self = Self {
        authorization: NotificationAuthorization::Unknown,
        presentation: NotificationPresentation::Unknown,
    };

    /// A desktop with no notification permission to ask for: its notification
    /// server shows what any program sends it, so Dure may notify. macOS has
    /// one, and compiles this only so its test runs there too.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    const NOTHING_TO_ASK: Self = Self::with_authorization(NotificationAuthorization::Authorized);

    const fn with_authorization(authorization: NotificationAuthorization) -> Self {
        Self {
            authorization,
            presentation: NotificationPresentation::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationStatus {
    authorization: NotificationAuthorization,
    sender: NotificationSender,
    bundle_identifier: &'static str,
    presentation: NotificationPresentation,
    detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationDispatchReceipt {
    accepted: bool,
    authorization: NotificationAuthorization,
    sender: NotificationSender,
    bundle_identifier: &'static str,
    presentation: NotificationPresentation,
    reason: Option<&'static str>,
    detail: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotificationPaneTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) window_label: Option<String>,
    pub(crate) desktop_id: String,
    pub(crate) panel_id: String,
    /// The Work conversation the alert's message is kept in, which a build
    /// that knows it opens instead of the pane. An older build reads the
    /// pane alone and opens it, as before (#3105).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) work: Option<NotificationWorkPlace>,
    /// The agent whose request the alert tells, which a build that knows it
    /// opens where Work answers it. An older build opens the pane (#4173).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
}

/// The person's conversation with an agent in Work, where its backend keeps
/// the agent's messages (#3105).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotificationWorkPlace {
    pub(crate) organization: String,
    pub(crate) conversation: String,
}

/// A team message a click on its alert opens (#1631).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotificationConversationTarget {
    /// The window that sent the alert, which opens it while it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) window_label: Option<String>,
    pub(crate) organization: String,
    pub(crate) conversation: String,
    pub(crate) seq: u64,
    /// The root of the thread the message is a reply in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thread: Option<u64>,
}

/// Work itself for a group, or, for an agent without a pane, its conversation
/// or the agent whose request the alert tells.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotificationWorkTarget {
    /// The window that sent the alert, which opens it while it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) window_label: Option<String>,
    #[serde(flatten)]
    pub(crate) place: Option<NotificationWorkPlace>,
    /// An older build opens Work itself (#4173).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
}

/// Where a click on a notification takes the person.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum NotificationTarget {
    Pane(NotificationPaneTarget),
    Conversation(NotificationConversationTarget),
    Work(NotificationWorkTarget),
}

#[cfg_attr(
    all(not(target_os = "macos"), not(test)),
    expect(dead_code, reason = "only macOS routes a click on a notification")
)]
impl NotificationTarget {
    /// The window that opens it; none is the main window's.
    pub(crate) fn window_label(&self) -> Option<&str> {
        match self {
            Self::Pane(target) => target.window_label.as_deref(),
            Self::Conversation(target) => target.window_label.as_deref(),
            Self::Work(target) => target.window_label.as_deref(),
        }
    }

    /// Whether any full window can open it: a message, which every window's
    /// Channels and Work show, unlike a pane, which only its own window
    /// holds. One of these whose window is gone goes to the window that asks
    /// next.
    pub(crate) fn any_window_opens(&self) -> bool {
        matches!(self, Self::Conversation(_) | Self::Work(_))
    }

    /// The words that name where it goes, each of which a route keeps
    /// within its bounds.
    pub(crate) fn route_words(&self) -> Vec<&str> {
        match self {
            Self::Pane(target) => {
                let mut words = vec![target.desktop_id.as_str(), target.panel_id.as_str()];
                if let Some(work) = &target.work {
                    words.extend([work.organization.as_str(), work.conversation.as_str()]);
                }
                words.extend(target.agent.as_deref());
                words
            }
            Self::Conversation(target) => {
                vec![target.organization.as_str(), target.conversation.as_str()]
            }
            Self::Work(target) => {
                let mut words = target.place.as_ref().map_or_else(Vec::new, |place| {
                    vec![place.organization.as_str(), place.conversation.as_str()]
                });
                words.extend(target.agent.as_deref());
                words
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotificationActivation {
    pub(crate) activation_id: String,
    pub(crate) target: NotificationTarget,
}

#[derive(Default)]
struct NotificationEventDedupe {
    order: VecDeque<String>,
    ids: HashSet<String>,
}

impl NotificationEventDedupe {
    fn claim(&mut self, event_id: &str, limit: usize) -> bool {
        if self.ids.contains(event_id) {
            return false;
        }
        self.ids.insert(event_id.to_string());
        self.order.push_back(event_id.to_string());
        while self.order.len() > limit {
            if let Some(retired) = self.order.pop_front() {
                self.ids.remove(&retired);
            }
        }
        true
    }

    fn release(&mut self, event_id: &str) {
        self.ids.remove(event_id);
        self.order.retain(|candidate| candidate != event_id);
    }
}

fn event_dedupe() -> &'static Mutex<NotificationEventDedupe> {
    static DEDUPE: OnceLock<Mutex<NotificationEventDedupe>> = OnceLock::new();
    DEDUPE.get_or_init(|| Mutex::new(NotificationEventDedupe::default()))
}

pub(crate) fn release_notification_event(event_id: &str) {
    event_dedupe()
        .lock()
        .expect("notification event dedupe lock poisoned")
        .release(event_id);
}

#[cfg(target_os = "macos")]
fn is_bundled_stable_dure_identity(
    configured_identifier: &str,
    executable: &Path,
    native_identifier: Option<&str>,
) -> bool {
    configured_identifier == DURE_BUNDLE_IDENTIFIER
        && native_identifier == Some(DURE_BUNDLE_IDENTIFIER)
        && crate::macos_notification_center::is_bundled_app_executable(executable)
}

fn is_bundled_stable_dure(app: &tauri::AppHandle) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Ok(executable) = std::env::current_exe() else {
            return false;
        };
        let native_identifier = crate::macos_notification_center::native_bundle_identifier();
        is_bundled_stable_dure_identity(
            &app.config().identifier,
            &executable,
            native_identifier.as_deref(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        app.config().identifier == DURE_BUNDLE_IDENTIFIER
    }
}

fn sender_for(app: &tauri::AppHandle) -> NotificationSender {
    if is_bundled_stable_dure(app) {
        NotificationSender::DureApp
    } else {
        NotificationSender::DureInstalledBridge
    }
}

/// Whether this app sends as bundled Dure, through its own notification
/// center, rather than through the installed app's bridge.
#[cfg(target_os = "macos")]
pub(crate) fn sends_as_dure_app(app: &tauri::AppHandle) -> bool {
    sender_for(app) == NotificationSender::DureApp
}

fn status(
    settings: NativeNotificationSettings,
    sender: NotificationSender,
    detail: Option<String>,
) -> NotificationStatus {
    NotificationStatus {
        authorization: settings.authorization,
        sender,
        bundle_identifier: DURE_BUNDLE_IDENTIFIER,
        presentation: settings.presentation,
        detail,
    }
}

fn rejected(
    settings: NativeNotificationSettings,
    sender: NotificationSender,
    reason: &'static str,
    detail: Option<String>,
) -> NotificationDispatchReceipt {
    NotificationDispatchReceipt {
        accepted: false,
        authorization: settings.authorization,
        sender,
        bundle_identifier: DURE_BUNDLE_IDENTIFIER,
        presentation: settings.presentation,
        reason: Some(reason),
        detail,
    }
}

#[cfg(target_os = "macos")]
fn notification_presentation(
    alert_style: objc2_user_notifications::UNAlertStyle,
) -> NotificationPresentation {
    use objc2_user_notifications::UNAlertStyle;

    match alert_style {
        UNAlertStyle::Banner => NotificationPresentation::Temporary,
        UNAlertStyle::Alert => NotificationPresentation::Persistent,
        UNAlertStyle::None => NotificationPresentation::Disabled,
        _ => NotificationPresentation::Unknown,
    }
}

#[cfg(target_os = "macos")]
fn native_settings() -> Result<NativeNotificationSettings, String> {
    use block2::RcBlock;
    use objc2_user_notifications::{
        UNAuthorizationStatus, UNNotificationSettings, UNUserNotificationCenter,
    };
    use std::ptr::NonNull;
    use std::sync::mpsc;
    use std::time::Duration;

    let (sender, receiver) = mpsc::sync_channel(1);
    let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: UserNotifications owns this non-null settings object for the
        // duration of the completion handler.
        let settings = unsafe { settings.as_ref() };
        let authorization = match settings.authorizationStatus() {
            UNAuthorizationStatus::NotDetermined => NotificationAuthorization::NotDetermined,
            UNAuthorizationStatus::Denied => NotificationAuthorization::Denied,
            UNAuthorizationStatus::Authorized
            | UNAuthorizationStatus::Provisional
            | UNAuthorizationStatus::Ephemeral => NotificationAuthorization::Authorized,
            _ => NotificationAuthorization::Unknown,
        };
        let _ = sender.send(NativeNotificationSettings {
            authorization,
            presentation: notification_presentation(settings.alertStyle()),
        });
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&handler);
    receiver
        .recv_timeout(Duration::from_secs(2))
        .map_err(|error| format!("notification authorization query timed out: {error}"))
}

#[cfg(target_os = "macos")]
fn native_request_authorization() -> Result<NotificationAuthorization, String> {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::NSError;
    use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};
    use std::sync::mpsc;
    use std::time::Duration;

    let (sender, receiver) = mpsc::sync_channel(1);
    let handler = RcBlock::new(move |granted: Bool, error: *mut NSError| {
        let result = if error.is_null() {
            Ok(granted.as_bool())
        } else {
            // SAFETY: UserNotifications owns this NSError for the duration of
            // the completion handler and guarantees a valid pointer here.
            let detail = unsafe { error.as_ref() }
                .map(|error| error.localizedDescription().to_string())
                .unwrap_or_else(|| {
                    "macOS rejected the notification authorization request".to_string()
                });
            Err(detail)
        };
        let _ = sender.send(result);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &handler,
        );
    match receiver
        .recv_timeout(Duration::from_secs(30))
        .map_err(|error| format!("notification authorization request timed out: {error}"))??
    {
        true => Ok(NotificationAuthorization::Authorized),
        false => Ok(NotificationAuthorization::Denied),
    }
}

#[cfg(target_os = "macos")]
pub(crate) async fn query_native_authorization() -> Result<NotificationAuthorization, String> {
    query_native_settings().await.map(|settings| settings.authorization)
}

#[cfg(target_os = "macos")]
async fn query_native_settings() -> Result<NativeNotificationSettings, String> {
    tokio::task::spawn_blocking(native_settings)
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(target_os = "macos")]
pub(crate) async fn request_native_authorization() -> Result<NotificationAuthorization, String> {
    tokio::task::spawn_blocking(native_request_authorization)
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command(async)]
pub async fn notification_status(app: tauri::AppHandle) -> NotificationStatus {
    let sender = sender_for(&app);
    #[cfg(target_os = "macos")]
    {
        if sender == NotificationSender::DureInstalledBridge {
            return status(
                NativeNotificationSettings::UNKNOWN,
                sender,
                Some(
                    "development builds deliver through the installed Dure bundle identity"
                        .to_string(),
                ),
            );
        }
        match query_native_settings().await {
            Ok(settings) => status(settings, sender, None),
            Err(error) => {
                eprintln!("[notification] authorization query failed: {error}");
                status(NativeNotificationSettings::UNKNOWN, sender, Some(error))
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        status(NativeNotificationSettings::NOTHING_TO_ASK, sender, None)
    }
}

#[tauri::command(async)]
pub async fn notification_request_authorization(app: tauri::AppHandle) -> NotificationStatus {
    let sender = sender_for(&app);
    #[cfg(target_os = "macos")]
    {
        if sender == NotificationSender::DureInstalledBridge {
            return status(
                NativeNotificationSettings::UNKNOWN,
                sender,
                Some(
                    "open the installed Dure notification settings or send a test notification"
                        .to_string(),
                ),
            );
        }
        match request_native_authorization().await {
            Ok(authorization) => match query_native_settings().await {
                Ok(settings) => status(settings, sender, None),
                Err(error) => status(
                    NativeNotificationSettings::with_authorization(authorization),
                    sender,
                    Some(error),
                ),
            },
            Err(error) => {
                eprintln!("[notification] authorization request failed: {error}");
                status(NativeNotificationSettings::UNKNOWN, sender, Some(error))
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        status(NativeNotificationSettings::NOTHING_TO_ASK, sender, None)
    }
}

/// Hands one notification to the system, as this app sends it there.
#[cfg(target_os = "macos")]
fn send(
    sender: NotificationSender,
    title: &str,
    body: &str,
    sound: Option<&str>,
    event_id: Option<&str>,
    target: Option<&NotificationTarget>,
) -> Result<(), String> {
    if sender == NotificationSender::DureApp {
        crate::macos_notification_center::dispatch(title, body, sound, event_id, target)
    } else {
        crate::macos_notification_bridge::dispatch(title, body, sound, event_id, target)
    }
}

/// Hands one notification to the system, as this app sends it there. Only
/// macOS routes a click on it, so the target goes nowhere here.
#[cfg(not(target_os = "macos"))]
fn send(
    _sender: NotificationSender,
    title: &str,
    body: &str,
    sound: Option<&str>,
    event_id: Option<&str>,
    _target: Option<&NotificationTarget>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::windows_notifications::dispatch(title, body, sound, event_id)
    }
    #[cfg(not(windows))]
    {
        crate::freedesktop_notifications::dispatch(title, body, sound, event_id)
    }
}

#[tauri::command(async)]
pub async fn notification_dispatch(
    app: tauri::AppHandle,
    title: String,
    body: String,
    sound: Option<String>,
    event_id: Option<String>,
    target: Option<NotificationTarget>,
) -> NotificationDispatchReceipt {
    let sender = sender_for(&app);
    #[cfg(target_os = "macos")]
    let (settings, authorization_detail) = if sender == NotificationSender::DureApp {
        match query_native_settings().await {
            Ok(settings) => (settings, None),
            Err(error) => {
                eprintln!("[notification] authorization query failed before dispatch: {error}");
                (NativeNotificationSettings::UNKNOWN, Some(error))
            }
        }
    } else {
        (NativeNotificationSettings::UNKNOWN, None)
    };
    #[cfg(not(target_os = "macos"))]
    let settings = NativeNotificationSettings::NOTHING_TO_ASK;
    #[cfg(not(target_os = "macos"))]
    let authorization_detail = None;

    if settings.authorization == NotificationAuthorization::Denied {
        return rejected(settings, sender, "permission-denied", None);
    }
    if settings.authorization == NotificationAuthorization::NotDetermined {
        return rejected(settings, sender, "permission-not-requested", None);
    }

    let exact_event_id = event_id.filter(|value| !value.is_empty());
    if exact_event_id.as_deref().is_some_and(|event_id| {
        !event_dedupe()
            .lock()
            .expect("notification event dedupe lock poisoned")
            .claim(event_id, 256)
    }) {
        return rejected(settings, sender, "duplicate-event", None);
    }

    let dispatch_event_id = exact_event_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        send(
            sender,
            &title,
            &body,
            sound.as_deref(),
            dispatch_event_id.as_deref(),
            target.as_ref(),
        )
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|result| result);

    match result {
        Ok(()) => NotificationDispatchReceipt {
            accepted: true,
            authorization: settings.authorization,
            sender,
            bundle_identifier: DURE_BUNDLE_IDENTIFIER,
            presentation: settings.presentation,
            reason: None,
            detail: authorization_detail,
        },
        Err(error) => {
            if let Some(event_id) = exact_event_id.as_deref() {
                release_notification_event(event_id);
            }
            let detail = authorization_detail
                .map(|authorization_error| format!("{authorization_error}; dispatch: {error}"))
                .unwrap_or_else(|| error.clone());
            eprintln!("[notification] dispatch failed: {error}");
            rejected(settings, sender, "dispatch-failed", Some(detail))
        }
    }
}

#[tauri::command]
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
pub fn notification_activation_take(
    window: tauri::WebviewWindow,
) -> Option<NotificationActivation> {
    #[cfg(target_os = "macos")]
    {
        crate::macos_notification_center::take_activation(window.label())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[tauri::command(async)]
pub async fn notification_open_settings(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let bundle_identifier = if is_bundled_stable_dure(&app) {
            app.config().identifier.as_str()
        } else {
            DURE_BUNDLE_IDENTIFIER
        };
        let url = format!(
            "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id={bundle_identifier}"
        );
        let status = std::process::Command::new("open")
            .arg(url)
            .status()
            .map_err(|error| error.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("open notification settings exited with {status}"))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err("notification settings deep-link is unavailable on this platform".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_and_receipt_use_stable_dure_identity() {
        let current = status(
            NativeNotificationSettings {
                authorization: NotificationAuthorization::Authorized,
                presentation: NotificationPresentation::Persistent,
            },
            NotificationSender::DureApp,
            None,
        );
        let receipt = rejected(
            NativeNotificationSettings::with_authorization(NotificationAuthorization::Denied),
            NotificationSender::DureInstalledBridge,
            "permission-denied",
            None,
        );

        assert_eq!(current.bundle_identifier, DURE_BUNDLE_IDENTIFIER);
        assert_eq!(receipt.bundle_identifier, DURE_BUNDLE_IDENTIFIER);
        assert_eq!(receipt.reason, Some("permission-denied"));
    }

    /// What the page reads off macOS, where it asks nothing else (#3549).
    #[test]
    fn a_desktop_with_no_permission_to_ask_says_dure_may_notify() {
        let current = status(
            NativeNotificationSettings::NOTHING_TO_ASK,
            NotificationSender::DureApp,
            None,
        );
        assert_eq!(
            serde_json::to_value(current).expect("json"),
            serde_json::json!({
                "authorization": "authorized",
                "sender": "dure-app",
                "bundleIdentifier": DURE_BUNDLE_IDENTIFIER,
                "presentation": "unknown",
                "detail": null,
            })
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_alert_style_maps_to_user_visible_persistence() {
        use objc2_user_notifications::UNAlertStyle;

        assert_eq!(
            notification_presentation(UNAlertStyle::Banner),
            NotificationPresentation::Temporary
        );
        assert_eq!(
            notification_presentation(UNAlertStyle::Alert),
            NotificationPresentation::Persistent
        );
        assert_eq!(
            notification_presentation(UNAlertStyle::None),
            NotificationPresentation::Disabled
        );
    }

    #[test]
    fn a_target_is_read_and_written_as_the_window_sends_it() {
        let pane: NotificationTarget = serde_json::from_value(serde_json::json!({
            "kind": "pane", "windowLabel": "main", "desktopId": "desk", "panelId": "agent:a",
        }))
        .expect("pane");
        assert_eq!(pane.window_label(), Some("main"));
        assert_eq!(pane.route_words(), ["desk", "agent:a"]);
        assert!(!pane.any_window_opens());
        let message: NotificationTarget = serde_json::from_value(serde_json::json!({
            "kind": "conversation", "organization": "org-1", "conversation": "cnv-1", "seq": 7,
        }))
        .expect("conversation");
        assert_eq!(message.window_label(), None);
        assert!(message.any_window_opens());
        assert_eq!(
            serde_json::to_value(&message).expect("json"),
            serde_json::json!({
                "kind": "conversation", "organization": "org-1", "conversation": "cnv-1", "seq": 7,
            })
        );
        assert_eq!(
            serde_json::to_value(NotificationActivation {
                activation_id: "a".to_string(),
                target: message,
            })
            .expect("json"),
            serde_json::json!({
                "activationId": "a",
                "target": { "kind": "conversation", "organization": "org-1", "conversation": "cnv-1", "seq": 7 },
            })
        );
        let kept: NotificationTarget = serde_json::from_value(serde_json::json!({
            "kind": "pane", "desktopId": "desk", "panelId": "agent:a",
            "work": { "organization": "org-1", "conversation": "cnv-1" },
        }))
        .expect("pane with its Work conversation");
        assert_eq!(kept.route_words(), ["desk", "agent:a", "org-1", "cnv-1"]);
        assert!(!kept.any_window_opens());
        for asking in [
            serde_json::json!({
                "kind": "pane", "desktopId": "desk", "panelId": "agent:a", "agent": "agent-a",
            }),
            serde_json::json!({ "kind": "work", "windowLabel": "main", "agent": "agent-a" }),
        ] {
            let read: NotificationTarget =
                serde_json::from_value(asking.clone()).expect("an agent's request");
            assert_eq!(read.route_words().last(), Some(&"agent-a"));
            assert_eq!(serde_json::to_value(read).expect("json"), asking);
        }
        let work: NotificationTarget = serde_json::from_value(serde_json::json!({
            "kind": "work", "windowLabel": "main", "organization": "org-1", "conversation": "cnv-1",
        }))
        .expect("work");
        let list = serde_json::json!({"kind": "work", "windowLabel": "main"});
        let group: NotificationTarget = serde_json::from_value(list.clone()).expect("Work list");
        assert!(group.route_words().is_empty());
        assert!(group.any_window_opens());
        assert_eq!(serde_json::to_value(group).unwrap(), list);
        assert_eq!(work.window_label(), Some("main"));
        assert_eq!(work.route_words(), ["org-1", "cnv-1"]);
        assert!(work.any_window_opens());
        assert_eq!(
            serde_json::to_value(&work).expect("json"),
            serde_json::json!({
                "kind": "work", "windowLabel": "main", "organization": "org-1", "conversation": "cnv-1",
            })
        );
        assert!(
            serde_json::from_value::<NotificationTarget>(serde_json::json!({
                "kind": "elsewhere", "desktopId": "desk", "panelId": "p",
            }))
            .is_err()
        );
    }

    /// A route as a build before #3105 reads it, which knows no Work
    /// conversation.
    #[derive(Debug, Deserialize, PartialEq, Eq)]
    #[serde(tag = "kind", rename_all = "camelCase")]
    enum OlderTarget {
        #[serde(rename_all = "camelCase")]
        Pane {
            window_label: Option<String>,
            desktop_id: String,
            panel_id: String,
        },
        #[serde(rename_all = "camelCase")]
        Conversation {
            window_label: Option<String>,
            organization: String,
            conversation: String,
            seq: u64,
            thread: Option<u64>,
        },
    }

    fn read_by_an_older_build(target: &NotificationTarget) -> Option<OlderTarget> {
        serde_json::from_value(serde_json::to_value(target).expect("json")).ok()
    }

    #[test]
    fn an_older_build_opens_the_pane_of_an_agent_message_kept_in_work() {
        let pane = NotificationPaneTarget {
            window_label: Some("main".to_string()),
            desktop_id: "desk".to_string(),
            panel_id: "agent:a".to_string(),
            work: None,
            agent: None,
        };
        let older_pane = Some(OlderTarget::Pane {
            window_label: Some("main".to_string()),
            desktop_id: "desk".to_string(),
            panel_id: "agent:a".to_string(),
        });
        // What an older build read before, it reads the same.
        assert_eq!(
            read_by_an_older_build(&NotificationTarget::Pane(pane.clone())),
            older_pane
        );
        // A message kept in Work names its pane as before, so an older build
        // opens the pane.
        let kept = NotificationTarget::Pane(NotificationPaneTarget {
            work: Some(NotificationWorkPlace {
                organization: "org-1".to_string(),
                conversation: "cnv-1".to_string(),
            }),
            ..pane
        });
        assert_eq!(read_by_an_older_build(&kept), older_pane);
        // An agent with no pane: its alert carried no route before, and an
        // older build reads none in it now, so it opens nothing, as then.
        let work = NotificationTarget::Work(NotificationWorkTarget {
            window_label: None,
            place: Some(NotificationWorkPlace {
                organization: "org-1".to_string(),
                conversation: "cnv-1".to_string(),
            }),
            agent: None,
        });
        assert_eq!(read_by_an_older_build(&work), None);
    }

    #[test]
    fn exact_event_dedupe_is_bounded_and_failed_events_can_be_released() {
        let mut dedupe = NotificationEventDedupe::default();
        assert!(dedupe.claim("event-1", 2));
        assert!(!dedupe.claim("event-1", 2));
        assert!(dedupe.claim("event-2", 2));
        assert!(dedupe.claim("event-3", 2));
        assert!(dedupe.claim("event-1", 2));
        dedupe.release("event-3");
        assert!(dedupe.claim("event-3", 2));
    }

    #[test]
    fn notification_sound_distinguishes_silence_default_and_named_sounds() {
        assert_eq!(
            native_notification_sound(None),
            NativeNotificationSound::Silent
        );
        assert_eq!(
            native_notification_sound(Some("")),
            NativeNotificationSound::Silent
        );
        assert_eq!(
            native_notification_sound(Some(SYSTEM_DEFAULT_SOUND_MARKER)),
            NativeNotificationSound::Default
        );
        assert_eq!(
            native_notification_sound(Some("Ping")),
            NativeNotificationSound::Named("Ping")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn channel_bundle_uses_bridge_without_public_notification_authorization() {
        let executable = Path::new(
            "/repo/src-tauri/target/debug/.dure-dev/dev-uiux/Dure.app/Contents/MacOS/dure",
        );
        let dev_identifier = "io.hebbian.ade.dev.a1b2c3d4e5";

        assert!(!is_bundled_stable_dure_identity(
            dev_identifier,
            executable,
            Some(dev_identifier),
        ));
        assert!(!is_bundled_stable_dure_identity(
            DURE_BUNDLE_IDENTIFIER,
            executable,
            Some("dev.dure.other"),
        ));
        assert!(!is_bundled_stable_dure_identity("", executable, Some("")));
        assert!(is_bundled_stable_dure_identity(
            DURE_BUNDLE_IDENTIFIER,
            executable,
            Some(DURE_BUNDLE_IDENTIFIER),
        ));
    }
}
