//! Dure's notifications on Windows, as toasts through WinRT
//! (`Windows.UI.Notifications`) (#2252).
//!
//! Each toast goes out under Dure's installed AppUserModelID (`io.hebbian.ade`,
//! which Tauri's NSIS installer writes onto the Start menu shortcut) with a
//! group and a unique tag chosen before it goes. That tag is the handle
//! `notification_withdrawal.rs` keeps so a deleted or edited team message's
//! toast can be taken out of Action Center with `RemoveGroupedTagWithId`.

use crate::desktop_notification::{
    native_notification_sound, NativeNotificationSound, NotificationActivation,
};
#[cfg(windows)]
use crate::desktop_notification::{NotificationTarget, DURE_BUNDLE_IDENTIFIER};
use crate::notification_activation::{activation_for, MAX_ACTIVATIONS};
#[cfg(windows)]
use crate::notification_withdrawal::{remember_delivered, still_delivered};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(windows)]
use windows::UI::Notifications::ToastNotification;

/// The toast group all Dure notifications share on Windows (at most 64 chars).
const GROUP: &str = "dure";

/// How Windows names a toast this app delivered: its tag, chosen before it
/// goes, under [`GROUP`] and [`DURE_BUNDLE_IDENTIFIER`].
#[cfg(windows)]
pub(crate) type Delivered = String;

fn format_tag(pid: u32, millis: u64, sequence: u64) -> String {
    format!("d-{pid:x}-{millis:x}-{sequence:x}")
}

fn next_tag() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let millis = u64::try_from(millis).unwrap_or(u64::MAX);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    format_tag(std::process::id(), millis, sequence)
}

/// Whether `ch` is a legal XML 1.0 `Char` (W3C XML 1.0 §2.2).
/// `XmlDocument::LoadXml` rejects illegal control characters such as NUL or
/// ESC even when entity-encoded, so they are dropped here.
fn is_valid_xml_char(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n'
            | '\r'
            | '\u{0020}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}'
    )
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if !is_valid_xml_char(ch) {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn toast_xml(title: &str, body: &str, sound: Option<&str>) -> String {
    let escaped_title = escape_xml(title);
    let escaped_body = escape_xml(body);
    let audio = match native_notification_sound(sound) {
        NativeNotificationSound::Silent => r#"<audio silent="true"/>"#,
        // Named macOS system sounds do not exist on Windows; omit `<audio>` so
        // Windows plays its default toast sound instead of failing or muting.
        NativeNotificationSound::Default | NativeNotificationSound::Named(_) => "",
    };
    if escaped_body.is_empty() {
        format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{escaped_title}</text></binding></visual>{audio}</toast>"
        )
    } else {
        format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{escaped_title}</text><text>{escaped_body}</text></binding></visual>{audio}</toast>"
        )
    }
}

enum ToastEvent {
    Activated,
    TimedOut,
    Dismissed,
    Failed,
    Withdrawn,
}

/// Each tag is minted once by this process. The native object keeps its
/// subscriptions alive, and the callbacks capture only the tag.
struct Toasts<T>(Mutex<VecDeque<(String, NotificationActivation, T)>>);

impl<T> Toasts<T> {
    const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    fn keep(&self, tag: &str, activation: NotificationActivation, toast: T) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.push_back((tag.to_owned(), activation, toast));
        if kept.len() > MAX_ACTIVATIONS {
            let oldest = kept.pop_front();
            // Releasing a native object can call Windows.
            drop(kept);
            drop(oldest);
        }
    }

    /// Return the native object for release outside the lock. Only the
    /// first terminal event can take it, and only a click takes the route.
    fn finish(&self, tag: &str, event: ToastEvent) -> Option<(T, Option<NotificationActivation>)> {
        // The banner can fade while the toast is still in Notification Center.
        if matches!(event, ToastEvent::TimedOut) {
            return None;
        }
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let index = kept.iter().position(|(key, _, _)| key == tag)?;
        let (_, activation, toast) = kept.remove(index)?;
        let clicked = matches!(event, ToastEvent::Activated).then_some(activation);
        Some((toast, clicked))
    }

    fn show(
        &self,
        tag: &str,
        activation: NotificationActivation,
        toast: T,
        show: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        // Show can deliver a callback before it returns.
        self.keep(tag, activation, toast);
        let result = show();
        if result.is_err() {
            let _ = self.finish(tag, ToastEvent::Failed);
        }
        result
    }
}

fn dispatch_with(
    event_id: Option<&str>,
    remember: impl FnOnce(&str, String) -> bool,
    show: impl FnOnce(&str) -> Result<(), String>,
    still_kept: impl FnOnce(&str, &String) -> bool,
    remove: impl FnOnce(&[String]),
) -> Result<(), String> {
    let tag = next_tag();
    // Remembered before it goes, so a withdrawal that arrives while Windows
    // posts it still finds it. One asked back already never goes.
    if let Some(event_id) = event_id {
        if !remember(event_id, tag.clone()) {
            return Ok(());
        }
    }
    let result = show(&tag);
    // A withdrawal while Windows was posting it found nothing in Action Center yet.
    if let (Ok(()), Some(event_id)) = (&result, event_id) {
        if !still_kept(event_id, &tag) {
            remove(std::slice::from_ref(&tag));
        }
    }
    result
}

#[cfg(windows)]
static TOASTS: Toasts<ToastNotification> = Toasts::new();

#[cfg(windows)]
fn on_event(tag: &str, event: ToastEvent) {
    if let Some((toast, clicked)) = TOASTS.finish(tag, event) {
        // The WinRT callback never waits for the UI or releases the toast.
        tauri::async_runtime::spawn_blocking(move || {
            drop(toast);
            if let Some(activation) = clicked {
                crate::notification_activation::record_activation(activation);
            }
        });
    }
}

#[cfg(windows)]
fn subscribe(toast: &ToastNotification, tag: &str) -> windows::core::Result<()> {
    use windows::core::IInspectable;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{
        ToastDismissalReason, ToastDismissedEventArgs, ToastFailedEventArgs,
    };

    type Handler<A> = TypedEventHandler<ToastNotification, A>;

    let clicked = tag.to_owned();
    toast.Activated(&Handler::<IInspectable>::new(move |_, _| {
        on_event(&clicked, ToastEvent::Activated);
        Ok(())
    }))?;
    let dismissed = tag.to_owned();
    toast.Dismissed(&Handler::<ToastDismissedEventArgs>::new(move |_, args| {
        let reason = args.as_ref().and_then(|args| args.Reason().ok());
        let event = if reason == Some(ToastDismissalReason::TimedOut) {
            ToastEvent::TimedOut
        } else {
            ToastEvent::Dismissed
        };
        on_event(&dismissed, event);
        Ok(())
    }))?;
    let failed = tag.to_owned();
    toast.Failed(&Handler::<ToastFailedEventArgs>::new(move |_, _| {
        on_event(&failed, ToastEvent::Failed);
        Ok(())
    }))?;
    Ok(())
}

#[cfg(windows)]
fn show_toast(
    tag: &str,
    title: &str,
    body: &str,
    sound: Option<&str>,
    activation: Option<NotificationActivation>,
) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::ToastNotificationManager;

    let xml = XmlDocument::new().map_err(|error| format!("toast xml init: {error}"))?;
    xml.LoadXml(&HSTRING::from(toast_xml(title, body, sound)))
        .map_err(|error| format!("toast xml load: {error}"))?;

    let toast = ToastNotification::CreateToastNotification(&xml)
        .map_err(|error| format!("toast create: {error}"))?;
    toast
        .SetTag(&HSTRING::from(tag))
        .map_err(|error| format!("toast tag: {error}"))?;
    toast
        .SetGroup(&HSTRING::from(GROUP))
        .map_err(|error| format!("toast group: {error}"))?;

    let aumid = HSTRING::from(DURE_BUNDLE_IDENTIFIER);
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&aumid)
        .map_err(|error| format!("toast notifier: {error}"))?;
    let show = || {
        notifier
            .Show(&toast)
            .map_err(|error| format!("toast show: {error}"))
    };
    let Some(activation) = activation else {
        return show();
    };
    subscribe(&toast, tag).map_err(|error| format!("toast handlers: {error}"))?;
    TOASTS.show(tag, activation, toast.clone(), show)
}

/// Shows one toast notification, tagged by a handle noted under `event_id` so
/// a withdrawal can remove it from Action Center.
#[cfg(windows)]
pub(crate) fn dispatch(
    title: &str,
    body: &str,
    sound: Option<&str>,
    event_id: Option<&str>,
    target: Option<&NotificationTarget>,
) -> Result<(), String> {
    let activation = target
        .map(|target| activation_for(event_id, target))
        .transpose()?;
    dispatch_with(
        event_id,
        remember_delivered,
        |tag| show_toast(tag, title, body, sound, activation),
        still_delivered,
        withdraw,
    )
}

/// Removes these toasts from Action Center under Dure's group and AppUserModelID.
/// One the person dismissed already stays gone.
#[cfg(windows)]
pub(crate) fn withdraw(tags: &[Delivered]) {
    use windows::core::HSTRING;
    use windows::UI::Notifications::ToastNotificationManager;

    for tag in tags {
        let _ = TOASTS.finish(tag, ToastEvent::Withdrawn);
    }
    let Ok(history) = ToastNotificationManager::History() else {
        return;
    };
    let group = HSTRING::from(GROUP);
    let aumid = HSTRING::from(DURE_BUNDLE_IDENTIFIER);
    for tag in tags {
        let _ = history.RemoveGroupedTagWithId(&HSTRING::from(tag), &group, &aumid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_notification::SYSTEM_DEFAULT_SOUND_MARKER;
    use crate::notification_activation::fixtures::{message, target, work};
    use std::sync::Arc;

    #[test]
    fn only_a_known_tag_gives_out_its_exact_target_once_even_after_timeout() {
        let toasts = Toasts::new();
        for route in [target(), message(Some("win-1-0")), work(None)] {
            let activation = activation_for(None, &route).unwrap();
            let toast = Arc::new(());
            toasts.keep("shown", activation.clone(), toast.clone());
            assert!(toasts.finish("unknown", ToastEvent::Activated).is_none());
            assert!(toasts.finish("shown", ToastEvent::TimedOut).is_none());
            assert_eq!(Arc::strong_count(&toast), 2);
            let (native, clicked) = toasts.finish("shown", ToastEvent::Activated).unwrap();
            assert!(Arc::ptr_eq(&native, &toast));
            assert_eq!(clicked, Some(activation));
            assert!(toasts.finish("shown", ToastEvent::Activated).is_none());
        }
    }

    #[test]
    fn the_oldest_toast_and_target_leave_together_at_the_limit() {
        let toasts = Toasts::new();
        let first = Arc::new(());
        let activation = activation_for(Some("event"), &target()).unwrap();
        toasts.keep("oldest", activation, first.clone());
        for id in 1..=MAX_ACTIVATIONS {
            let tag = id.to_string();
            let activation = activation_for(Some(&tag), &work(None)).unwrap();
            toasts.keep(&tag, activation, Arc::new(()));
        }
        assert_eq!(Arc::strong_count(&first), 1);
        assert!(toasts.finish("oldest", ToastEvent::Activated).is_none());
        for id in 1..=MAX_ACTIVATIONS {
            let tag = id.to_string();
            let (_, clicked) = toasts.finish(&tag, ToastEvent::Activated).unwrap();
            assert_eq!(clicked.unwrap().activation_id, tag);
        }
    }

    #[test]
    fn dismissal_failure_and_withdrawal_retire_the_toast_without_opening_it() {
        let toasts = Toasts::new();
        for event in [
            ToastEvent::Dismissed,
            ToastEvent::Failed,
            ToastEvent::Withdrawn,
        ] {
            let activation = activation_for(None, &message(None)).unwrap();
            toasts.keep("shown", activation, ());
            assert_eq!(toasts.finish("shown", event), Some(((), None)));
            assert!(toasts.finish("shown", ToastEvent::Activated).is_none());
        }
    }

    #[test]
    fn a_failed_show_leaves_no_clickable_target() {
        let toasts = Toasts::new();
        let activation = activation_for(None, &target()).unwrap();
        let result = toasts.show("failed", activation, (), || Err("denied".to_string()));
        assert_eq!(result, Err("denied".to_string()));
        assert!(toasts.finish("failed", ToastEvent::Activated).is_none());
    }

    #[test]
    fn a_withdrawal_during_show_can_take_the_target_before_show_returns() {
        let toasts = Toasts::new();
        let activation = activation_for(None, &work(None)).unwrap();
        toasts
            .show("gone", activation, (), || {
                assert_eq!(
                    toasts.finish("gone", ToastEvent::Withdrawn),
                    Some(((), None))
                );
                Ok(())
            })
            .unwrap();
        assert!(toasts.finish("gone", ToastEvent::Activated).is_none());
    }

    /// Windows limits a toast notification's tag and group to 64 characters.
    const MAX_TAG_CHARS: usize = 64;

    #[test]
    fn toast_xml_escapes_markup_and_drops_illegal_xml_control_characters() {
        let xml = toast_xml(
            "Codex & <Agent> \"1\" 'ok'",
            "line1\nline2\t\r\0\x07\x1b\x0b\x0c\u{FFFE}\u{FFFF}안녕",
            Some(SYSTEM_DEFAULT_SOUND_MARKER),
        );
        assert_eq!(
            xml,
            "<toast><visual><binding template=\"ToastGeneric\"><text>Codex &amp; &lt;Agent&gt; &quot;1&quot; &apos;ok&apos;</text><text>line1\nline2\t\r안녕</text></binding></visual></toast>"
        );
    }

    #[test]
    fn toast_xml_omits_empty_body_and_honors_silent_versus_sound() {
        assert_eq!(
            toast_xml("Dure", "", None),
            "<toast><visual><binding template=\"ToastGeneric\"><text>Dure</text></binding></visual><audio silent=\"true\"/></toast>"
        );
        assert_eq!(
            toast_xml("Dure", "\0\x07", Some("")),
            "<toast><visual><binding template=\"ToastGeneric\"><text>Dure</text></binding></visual><audio silent=\"true\"/></toast>"
        );
        assert_eq!(
            toast_xml("Dure", "Approval needed", Some(SYSTEM_DEFAULT_SOUND_MARKER)),
            "<toast><visual><binding template=\"ToastGeneric\"><text>Dure</text><text>Approval needed</text></binding></visual></toast>"
        );
        assert_eq!(
            toast_xml("Dure", "Approval needed", Some("Ping")),
            "<toast><visual><binding template=\"ToastGeneric\"><text>Dure</text><text>Approval needed</text></binding></visual></toast>"
        );
    }

    #[test]
    fn toast_tags_and_group_stay_within_windows_limits_and_do_not_collide() {
        assert!(!GROUP.is_empty());
        assert!(GROUP.encode_utf16().count() <= MAX_TAG_CHARS);

        let worst = format_tag(u32::MAX, u64::MAX, u64::MAX);
        assert!(!worst.is_empty());
        assert!(worst.is_ascii());
        assert!(worst.encode_utf16().count() <= MAX_TAG_CHARS);

        let first = next_tag();
        let second = next_tag();
        assert_ne!(first, second);
        assert!(first.encode_utf16().count() <= MAX_TAG_CHARS);
        assert!(second.encode_utf16().count() <= MAX_TAG_CHARS);
    }

    #[test]
    fn early_withdrawal_skips_showing_the_toast() {
        let mut shown = false;
        let mut removed = false;
        let result = dispatch_with(
            Some("team:deleted-early"),
            |_, _| false,
            |_| {
                shown = true;
                Ok(())
            },
            |_, _| true,
            |_| removed = true,
        );
        assert_eq!(result, Ok(()));
        assert!(!shown);
        assert!(!removed);
    }

    #[test]
    fn withdrawal_during_show_removes_the_exact_tag_after_show_succeeds() {
        let mut remembered_tag = None;
        let mut shown_tag = None;
        let mut checked_tag = None;
        let mut removed_tags = Vec::new();
        let result = dispatch_with(
            Some("team:deleted-in-flight"),
            |event_id, tag| {
                assert_eq!(event_id, "team:deleted-in-flight");
                remembered_tag = Some(tag);
                true
            },
            |tag| {
                shown_tag = Some(tag.to_string());
                Ok(())
            },
            |event_id, tag| {
                assert_eq!(event_id, "team:deleted-in-flight");
                checked_tag = Some(tag.clone());
                false
            },
            |tags| removed_tags.extend_from_slice(tags),
        );
        assert_eq!(result, Ok(()));
        assert!(remembered_tag.is_some());
        assert_eq!(shown_tag, remembered_tag);
        assert_eq!(checked_tag, remembered_tag);
        assert_eq!(removed_tags, vec![remembered_tag.unwrap()]);
    }

    #[test]
    fn delivered_toast_that_is_still_kept_is_not_removed() {
        let mut removed = false;
        let result = dispatch_with(
            Some("team:kept"),
            |_, _| true,
            |_| Ok(()),
            |_, _| true,
            |_| removed = true,
        );
        assert_eq!(result, Ok(()));
        assert!(!removed);
    }

    #[test]
    fn failed_show_propagates_error_without_removing() {
        let mut checked = false;
        let mut removed = false;
        let result = dispatch_with(
            Some("team:failed"),
            |_, _| true,
            |_| Err("toast show: denied".to_string()),
            |_, _| {
                checked = true;
                false
            },
            |_| removed = true,
        );
        assert_eq!(result, Err("toast show: denied".to_string()));
        assert!(!checked);
        assert!(!removed);
    }

    #[test]
    fn dispatch_without_event_id_shows_without_withdrawal_bookkeeping() {
        let mut remembered = false;
        let mut shown_tag = None;
        let mut checked = false;
        let mut removed = false;
        let result = dispatch_with(
            None,
            |_, _| {
                remembered = true;
                true
            },
            |tag| {
                shown_tag = Some(tag.to_string());
                Ok(())
            },
            |_, _| {
                checked = true;
                true
            },
            |_| removed = true,
        );
        assert_eq!(result, Ok(()));
        assert!(!remembered);
        assert!(!checked);
        assert!(!removed);
        assert!(shown_tag
            .as_deref()
            .is_some_and(|tag| !tag.is_empty() && tag.encode_utf16().count() <= MAX_TAG_CHARS));
    }
}
