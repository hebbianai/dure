//! Dure's notifications on Windows, as toasts through WinRT
//! (`Windows.UI.Notifications`) (#2252).
//!
//! Each toast goes out under Dure's installed AppUserModelID (`io.hebbian.ade`,
//! which Tauri's NSIS installer writes onto the Start menu shortcut) with a
//! group and a unique tag chosen before it goes. That tag is the handle
//! `notification_withdrawal.rs` keeps so a deleted or edited team message's
//! toast can be taken out of Action Center with `RemoveGroupedTagWithId`.

#[cfg(windows)]
use crate::desktop_notification::DURE_BUNDLE_IDENTIFIER;
use crate::desktop_notification::{native_notification_sound, NativeNotificationSound};
#[cfg(windows)]
use crate::notification_withdrawal::{remember_delivered, still_delivered};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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
fn show_toast(tag: &str, title: &str, body: &str, sound: Option<&str>) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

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
    notifier
        .Show(&toast)
        .map_err(|error| format!("toast show: {error}"))
}

/// Shows one toast notification, tagged by a handle noted under `event_id` so
/// a withdrawal can remove it from Action Center.
#[cfg(windows)]
pub(crate) fn dispatch(
    title: &str,
    body: &str,
    sound: Option<&str>,
    event_id: Option<&str>,
) -> Result<(), String> {
    dispatch_with(
        event_id,
        remember_delivered,
        |tag| show_toast(tag, title, body, sound),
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
