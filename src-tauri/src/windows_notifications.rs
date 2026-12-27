//! Dure's notifications on Windows, as toasts of the app the installer
//! registered: Windows shows one only for an app it knows by its identifier,
//! which the installer writes into the Start menu entry.

use crate::desktop_notification::{native_notification_sound, NativeNotificationSound};
use crate::notification_withdrawal::{may_deliver, remember_delivered};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use windows::core::HSTRING;
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

/// Every toast's group; a toast is found again by its tag in it.
const GROUP: &str = "dure";

/// A notification as Windows names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Delivered {
    tag: String,
}

static SENDER: OnceLock<HSTRING> = OnceLock::new();

/// The identifier the installer registered this app by.
pub(crate) fn sent_as(identifier: &str) {
    let _ = SENDER.set(HSTRING::from(identifier));
}

fn sender() -> Result<&'static HSTRING, String> {
    SENDER
        .get()
        .ok_or_else(|| "notifications are not ready yet".to_string())
}

/// A tag no other toast has, also one an earlier run of the app left shown.
fn next_tag() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let started = std::process::id();
    format!("{started:x}-{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// The toast as Windows reads it. The texts are set on the document, so
/// nothing in them is read as markup.
fn toast(title: &str, body: &str, sound: Option<&str>) -> windows::core::Result<XmlDocument> {
    let audio = match native_notification_sound(sound) {
        NativeNotificationSound::Silent => r#"<audio silent="true"/>"#,
        // Windows has no sound by the name another system gives one.
        NativeNotificationSound::Default | NativeNotificationSound::Named(_) => "",
    };
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(format!(
        r#"<toast><visual><binding template="ToastGeneric"><text/><text/></binding></visual>{audio}</toast>"#
    )))?;
    let texts = document.GetElementsByTagName(&HSTRING::from("text"))?;
    for (index, text) in (0..).zip([title, body]) {
        texts.Item(index)?.SetInnerText(&HSTRING::from(text))?;
    }
    Ok(document)
}

fn notify(title: &str, body: &str, sound: Option<&str>) -> Result<Delivered, String> {
    let sender = sender()?;
    let tag = next_tag();
    let show = || -> windows::core::Result<()> {
        let toast = ToastNotification::CreateToastNotification(&toast(title, body, sound)?)?;
        toast.SetTag(&HSTRING::from(tag.as_str()))?;
        toast.SetGroup(&HSTRING::from(GROUP))?;
        ToastNotificationManager::CreateToastNotifierWithId(sender)?.Show(&toast)
    };
    show().map_err(|error| format!("Windows did not show the notification: {error}"))?;
    Ok(Delivered { tag })
}

/// Shows one notification, noted by its event id so a withdrawal finds it.
/// One asked back before it goes never goes; one asked back while it goes
/// is taken off as soon as it is shown.
pub(crate) fn dispatch(
    title: &str,
    body: &str,
    sound: Option<&str>,
    event_id: Option<&str>,
) -> Result<(), String> {
    if event_id.is_some_and(|event_id| !may_deliver(event_id)) {
        return Ok(());
    }
    let delivered = notify(title, body, sound)?;
    if let Some(event_id) = event_id {
        if !remember_delivered(event_id, delivered.clone()) {
            withdraw(std::slice::from_ref(&delivered));
        }
    }
    Ok(())
}

/// Takes these notifications off the screen and out of the notification
/// centre. One the person closed already stays as it is.
pub(crate) fn withdraw(delivered: &[Delivered]) {
    let (Ok(sender), Ok(history)) = (sender(), ToastNotificationManager::History()) else {
        return;
    };
    for each in delivered {
        let _ = history.RemoveGroupedTagWithId(
            &HSTRING::from(each.tag.as_str()),
            &HSTRING::from(GROUP),
            sender,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toast_shows_what_it_is_given_as_text() {
        let title = "<b>Done</b> & more";
        let shown = toast(title, "line", None).unwrap();
        let texts = shown.GetElementsByTagName(&HSTRING::from("text")).unwrap();
        assert_eq!(texts.Item(0).unwrap().InnerText().unwrap(), title);
        assert_eq!(texts.Length().unwrap(), 2);
        assert!(shown.GetXml().unwrap().to_string().contains("silent"));
        assert_ne!(next_tag(), next_tag());
    }
}
