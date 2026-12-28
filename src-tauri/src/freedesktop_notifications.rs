//! Dure's notifications on Linux, through the freedesktop notification
//! server (#1937). Each one goes out on one session bus connection kept for
//! the app's life, and the id the server answers is what a withdrawal closes
//! it by.
//!
//! The connection outlives its notifications because servers like GNOME's
//! close a notification once the connection that sent it goes away. An id
//! means something only to the server that gave it, so it is kept with that
//! server's unique bus name and closed there: once that server is gone, a
//! withdrawal reaches no other one, which may have given the same id to
//! another app's notification.

use crate::desktop_notification::{NativeNotificationSound, native_notification_sound};
use crate::notification_withdrawal::{may_deliver, remember_delivered};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::names::OwnedUniqueName;
use zbus::zvariant::Value;

const SERVER: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const INTERFACE: &str = "org.freedesktop.Notifications";
/// The server's own rule for how long a notification shows.
const SERVER_TIMEOUT: i32 = -1;
/// How long a server may take to answer, the bus starting it for the first
/// notification included.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// A notification as the server that shows it names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Delivered {
    // Even unique names can be reused by a restarted bus.
    #[cfg(target_os = "linux")]
    bus: String,
    server: OwnedUniqueName,
    id: u32,
}

/// The connection notifications go out on, once one is open.
fn kept() -> MutexGuard<'static, Option<Connection>> {
    static KEPT: OnceLock<Mutex<Option<Connection>>> = OnceLock::new();
    KEPT.get_or_init(|| Mutex::new(None))
        .lock()
        .expect("notification connection lock poisoned")
}

/// The kept connection, opened now when there is none. It is opened under
/// the lock, so two notifications never open two connections.
fn connection() -> Result<Connection, String> {
    let mut kept = kept();
    let context = match kept.as_ref() {
        None => "session bus",
        #[cfg(target_os = "linux")]
        Some(connection) if stopped(connection) => "notification server",
        Some(connection) => return Ok(connection.clone()),
    };
    *kept = None;
    let connection = zbus::blocking::connection::Builder::session()
        .and_then(|builder| builder.method_timeout(ANSWER_TIMEOUT).build())
        .map_err(|error| format!("{context}: {error}"))?;
    *kept = Some(connection.clone());
    Ok(connection)
}

/// Forgets this connection once it broke, so the next notification opens
/// another; one opened meanwhile stays.
fn forget(broken: &Connection) {
    let mut kept = kept();
    if kept.as_ref().is_some_and(|connection| {
        #[cfg(target_os = "linux")]
        if connection.server_guid() != broken.server_guid() {
            return false;
        }
        connection.unique_name() == broken.unique_name()
    }) {
        *kept = None;
    }
}

/// zbus closes its message streams when its socket reader exits, even
/// if the socket is still writable. Check locally before sending: retrying
/// a Notify already written to the server could show it twice.
#[cfg(target_os = "linux")]
fn stopped(connection: &Connection) -> bool {
    use zbus::export::futures_core::stream::FusedStream;
    zbus::MessageStream::from(connection.inner()).is_terminated()
}

/// Whether the connection itself broke, rather than a server not answering
/// in time: only then is it opened again, since dropping one that works
/// would close what was shown on it.
fn broke(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::InputOutput(io) if io.kind() != std::io::ErrorKind::TimedOut)
}

fn notification_failed(connection: &Connection, error: &zbus::Error) {
    let lost = broke(error);
    #[cfg(target_os = "linux")]
    let lost = lost || stopped(connection);
    if lost {
        forget(connection);
    }
}

/// The name this app goes by on the server, and its icon: the executable's,
/// as the notification plugin sent them before.
fn app_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// The hints a notification carries: only its sound, when it has one.
fn hints(sound: Option<&str>) -> HashMap<&'static str, Value<'_>> {
    let name = match native_notification_sound(sound) {
        NativeNotificationSound::Silent => return HashMap::new(),
        // As the notification plugin named the system's default sound.
        NativeNotificationSound::Default => "default",
        NativeNotificationSound::Named(name) => name,
    };
    HashMap::from([("sound-name", Value::from(name))])
}

/// Shows one notification and says how its server names it.
fn notify(title: &str, body: &str, sound: Option<&str>) -> Result<Delivered, String> {
    let connection = connection()?;
    let app = app_name();
    let no_actions: &[&str] = &[];
    let reply = connection
        .call_method(
            Some(SERVER),
            PATH,
            Some(INTERFACE),
            "Notify",
            &(
                &app,
                0u32,
                &app,
                title,
                body,
                no_actions,
                hints(sound),
                SERVER_TIMEOUT,
            ),
        )
        .inspect_err(|error| notification_failed(&connection, error))
        .map_err(|error| format!("notification server: {error}"))?;
    let id = reply
        .body()
        .deserialize::<u32>()
        .map_err(|error| format!("notification server answered no id: {error}"))?;
    let server = reply
        .header()
        .sender()
        .map(|sender| OwnedUniqueName::from(sender.to_owned()))
        .ok_or("notification server answered without its name")?;
    Ok(Delivered {
        #[cfg(target_os = "linux")]
        bus: connection.server_guid().to_owned(),
        server,
        id,
    })
}

/// Shows one notification, noted by its event id so a withdrawal finds it.
/// One asked back before it goes never goes; one asked back while it goes
/// is closed as soon as the server names it.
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

/// Closes these notifications, each on the server that showed it. One the
/// person closed already, or whose server is gone, stays as it is.
pub(crate) fn withdraw(delivered: &[Delivered]) {
    // The server's name and id find it, from the connection that showed it
    // or, once that one broke, from the next.
    let Ok(connection) = connection() else {
        return;
    };
    for each in delivered {
        #[cfg(target_os = "linux")]
        if each.bus != connection.server_guid() {
            continue;
        }
        let _ = connection.call_method(
            Some(&each.server),
            PATH,
            Some(INTERFACE),
            "CloseNotification",
            &(each.id,),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_carries_only_the_sound_it_asks_for() {
        assert!(hints(None).is_empty());
        assert!(hints(Some("")).is_empty());
        assert_eq!(
            hints(Some(
                crate::desktop_notification::SYSTEM_DEFAULT_SOUND_MARKER
            )),
            HashMap::from([("sound-name", Value::from("default"))])
        );
        assert_eq!(
            hints(Some("message-new-instant")),
            HashMap::from([("sound-name", Value::from("message-new-instant"))])
        );
    }

    #[test]
    fn only_a_broken_connection_is_opened_again() {
        let io = |kind| zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(kind)));
        assert!(broke(&io(std::io::ErrorKind::BrokenPipe)));
        assert!(broke(&io(std::io::ErrorKind::UnexpectedEof)));
        assert!(!broke(&io(std::io::ErrorKind::TimedOut)));
        assert!(!broke(&zbus::Error::InvalidReply));
    }

    #[test]
    fn an_id_names_a_notification_only_on_the_server_that_gave_it() {
        let named = |server: &str, id| Delivered {
            #[cfg(target_os = "linux")]
            bus: "one bus".to_owned(),
            server: OwnedUniqueName::try_from(server).expect("unique name"),
            id,
        };
        assert_eq!(named(":1.7", 3), named(":1.7", 3));
        assert_ne!(named(":1.7", 3), named(":1.9", 3));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod session_bus_tests;
