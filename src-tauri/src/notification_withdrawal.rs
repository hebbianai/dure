//! Withdrawing a notification this app delivered (#1631, #1937): a team chat
//! alert whose message was taken down, deleted or edited is taken off the
//! system's notification list.
//!
//! The system names each notification it shows, and that name is remembered
//! here by the exact event id the renderer gave: the request identifier
//! bundled Dure gives macOS's notification center, the id a freedesktop
//! notification server answers on Linux, or the tag Dure gives a toast on
//! Windows. Unbundled macOS builds send through
//! the installed app's bridge, which keeps no such name, so there a
//! withdrawal answers that it is unsupported and changes nothing. The event
//! id stays claimed either way: a withdrawn message never alerts again.

#[cfg(all(unix, not(target_os = "macos")))]
use crate::freedesktop_notifications as system;
#[cfg(target_os = "macos")]
use crate::macos_notification_center as system;
#[cfg(windows)]
use crate::windows_notifications as system;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

/// How the system names a notification it shows.
type Delivered = system::Delivered;

/// As many as the exact event dedupe keeps.
const REMEMBERED: usize = 256;
/// The most event ids one withdrawal takes: as many as are remembered.
const MAX_WITHDRAWN: usize = REMEMBERED;
/// The longest event id a withdrawal takes.
const MAX_EVENT_ID_BYTES: usize = 512;

/// How the system names the newest notifications delivered, by event id.
struct DeliveredNotifications<H> {
    order: VecDeque<String>,
    identifiers: HashMap<String, H>,
    /// Event ids asked back before their notification went out: it never
    /// goes.
    early: VecDeque<String>,
}

impl<H> Default for DeliveredNotifications<H> {
    fn default() -> Self {
        Self {
            order: VecDeque::new(),
            identifiers: HashMap::new(),
            early: VecDeque::new(),
        }
    }
}

impl<H> DeliveredNotifications<H> {
    /// Whether this event's notification may go: false, once, when it was
    /// asked back before it went.
    fn may_go(&mut self, event_id: &str) -> bool {
        match self.early.iter().position(|early| early == event_id) {
            Some(index) => {
                self.early.remove(index);
                false
            }
            None => true,
        }
    }

    /// Notes how the system names this event's notification; false when it
    /// was asked back already, and so must not go or stay.
    fn remember(&mut self, event_id: &str, identifier: H, limit: usize) -> bool {
        if !self.may_go(event_id) {
            return false;
        }
        if self
            .identifiers
            .insert(event_id.to_string(), identifier)
            .is_none()
        {
            self.order.push_back(event_id.to_string());
        }
        while self.order.len() > limit {
            if let Some(retired) = self.order.pop_front() {
                self.identifiers.remove(&retired);
            }
        }
        true
    }

    /// The identifiers delivered for these event ids, forgotten as they are
    /// given. An id not delivered yet is noted, so its notification never
    /// goes; one forgotten gives none.
    fn take(&mut self, event_ids: &[String], limit: usize) -> Vec<H> {
        let mut taken = Vec::new();
        for event_id in event_ids {
            match self.identifiers.remove(event_id) {
                Some(identifier) => taken.push(identifier),
                None if !self.early.contains(event_id) => {
                    self.early.push_back(event_id.clone());
                    while self.early.len() > limit {
                        self.early.pop_front();
                    }
                }
                None => {}
            }
        }
        if !taken.is_empty() {
            let identifiers = &self.identifiers;
            self.order
                .retain(|event_id| identifiers.contains_key(event_id));
        }
        taken
    }
}

impl<H: PartialEq> DeliveredNotifications<H> {
    /// Whether this event is still remembered as this notification: not
    /// once a withdrawal took it.
    fn holds(&self, event_id: &str, identifier: &H) -> bool {
        self.identifiers
            .get(event_id)
            .is_some_and(|kept| kept == identifier)
    }
}

fn delivered() -> &'static Mutex<DeliveredNotifications<Delivered>> {
    static DELIVERED: OnceLock<Mutex<DeliveredNotifications<Delivered>>> = OnceLock::new();
    DELIVERED.get_or_init(|| Mutex::new(DeliveredNotifications::default()))
}

/// Notes how the system names this event's notification: false when it was
/// asked back already, and so must not go, or must go again at once. A
/// sender that names its notification before it goes notes it then; one
/// whose system names it as it is shown notes it after.
pub(crate) fn remember_delivered(event_id: &str, identifier: Delivered) -> bool {
    delivered()
        .lock()
        .expect("delivered notifications lock poisoned")
        .remember(event_id, identifier, REMEMBERED)
}

/// Whether this event's notification may go, for a sender that learns its
/// name only once it is shown: false when it was asked back already.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
pub(crate) fn may_deliver(event_id: &str) -> bool {
    delivered()
        .lock()
        .expect("delivered notifications lock poisoned")
        .may_go(event_id)
}

/// Whether a notification noted before it went is still remembered: false
/// when a withdrawal took it meanwhile, while the system was adding it.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
pub(crate) fn still_delivered(event_id: &str, identifier: &Delivered) -> bool {
    delivered()
        .lock()
        .expect("delivered notifications lock poisoned")
        .holds(event_id, identifier)
}

/// The event ids a withdrawal may take: at most so many, each a sane length.
fn bounded(event_ids: Vec<String>) -> Vec<String> {
    event_ids
        .into_iter()
        .filter(|event_id| !event_id.is_empty() && event_id.len() <= MAX_EVENT_ID_BYTES)
        .take(MAX_WITHDRAWN)
        .collect()
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationWithdrawReceipt {
    /// Whether this app can take a delivered notification back here.
    pub supported: bool,
    /// How many it took back: those it delivered and still knew of.
    pub withdrawn: usize,
}

#[tauri::command]
pub async fn notification_withdraw(
    app: tauri::AppHandle,
    event_ids: Vec<String>,
) -> NotificationWithdrawReceipt {
    let supported = can_withdraw(&app);
    // Taken where it cannot be withdrawn too: it is not shown again either.
    let identifiers = delivered()
        .lock()
        .expect("delivered notifications lock poisoned")
        .take(&bounded(event_ids), REMEMBERED);
    let withdrawn = if supported {
        withdraw_now(identifiers).await
    } else {
        0
    };
    NotificationWithdrawReceipt {
        supported,
        withdrawn,
    }
}

/// Only bundled Dure sends through macOS's notification center.
#[cfg(target_os = "macos")]
fn can_withdraw(app: &tauri::AppHandle) -> bool {
    crate::desktop_notification::sends_as_dure_app(app)
}

#[cfg(not(target_os = "macos"))]
fn can_withdraw(_app: &tauri::AppHandle) -> bool {
    true
}

async fn withdraw_now(identifiers: Vec<Delivered>) -> usize {
    let withdrawn = identifiers.len();
    if withdrawn > 0 {
        let _ = tokio::task::spawn_blocking(move || system::withdraw(&identifiers)).await;
    }
    withdrawn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivered_notification_is_found_once_by_its_event_id() {
        let mut delivered = DeliveredNotifications::<&str>::default();
        assert!(delivered.remember("team:a", "dure-target-v2:a", 4));
        assert!(delivered.remember("team:b", "dure-target-v2:b", 4));
        assert_eq!(
            delivered.take(&["team:b".to_string(), "team:unknown".to_string()], 4),
            vec!["dure-target-v2:b"]
        );
        assert!(delivered.take(&["team:b".to_string()], 4).is_empty());
        assert_eq!(
            delivered.take(&["team:a".to_string()], 4),
            vec!["dure-target-v2:a"]
        );
        assert!(delivered.order.is_empty());
    }

    #[test]
    fn a_notification_taken_while_it_goes_is_no_longer_held() {
        let mut delivered = DeliveredNotifications::<&str>::default();
        assert!(delivered.remember("team:d", "dure-target-v2:d", 4));
        assert!(delivered.holds("team:d", &"dure-target-v2:d"));
        assert!(!delivered.holds("team:d", &"dure-target-v2:other"));
        delivered.take(&["team:d".to_string()], 4);
        assert!(!delivered.holds("team:d", &"dure-target-v2:d"));
    }

    #[test]
    fn a_notification_asked_back_before_it_goes_never_goes() {
        let mut delivered = DeliveredNotifications::<&str>::default();
        assert!(delivered.take(&["team:c".to_string()], 4).is_empty());
        assert!(!delivered.remember("team:c", "dure-target-v2:c", 4));
        // Once: the same event later goes as any other.
        assert!(delivered.remember("team:c", "dure-target-v2:c", 4));
        for index in 0..6 {
            delivered.take(&[format!("team:early-{index}")], 4);
        }
        assert_eq!(delivered.early.len(), 4);
    }

    /// A sender whose system names the notification only as it shows it
    /// (Linux): asked first whether it may go, it notes the name after.
    #[test]
    fn a_notification_named_as_it_is_shown_is_kept_only_while_wanted() {
        let mut delivered = DeliveredNotifications::<u32>::default();
        // Asked back before it went: it never goes, once.
        delivered.take(&["team:e".to_string()], 4);
        assert!(!delivered.may_go("team:e"));
        assert!(delivered.may_go("team:e"));
        // Asked back while it went: it is not kept, so it goes again at once.
        assert!(delivered.may_go("team:f"));
        assert!(delivered.take(&["team:f".to_string()], 4).is_empty());
        assert!(!delivered.remember("team:f", 7, 4));
        assert!(delivered.identifiers.is_empty());
        // Not asked back: kept, and found by the next withdrawal.
        assert!(delivered.may_go("team:g"));
        assert!(delivered.remember("team:g", 8, 4));
        assert_eq!(delivered.take(&["team:g".to_string()], 4), vec![8]);
    }

    #[test]
    fn it_remembers_only_the_newest_notifications() {
        let mut delivered = DeliveredNotifications::<String>::default();
        for index in 0..6 {
            delivered.remember(&format!("team:{index}"), format!("id-{index}"), 4);
        }
        assert_eq!(delivered.identifiers.len(), 4);
        assert!(delivered.take(&["team:1".to_string()], 4).is_empty());
        assert_eq!(
            delivered.take(&["team:5".to_string()], 4),
            vec!["id-5".to_string()]
        );
        // The same event again keeps one entry, with its newest request.
        delivered.remember("team:2", "id-2b".to_string(), 4);
        assert_eq!(delivered.order.len(), 3);
        assert_eq!(
            delivered.take(&["team:2".to_string()], 4),
            vec!["id-2b".to_string()]
        );
    }

    #[test]
    fn a_withdrawal_takes_so_many_sane_event_ids() {
        let ids: Vec<String> = ["".to_string(), "x".repeat(MAX_EVENT_ID_BYTES + 1)]
            .into_iter()
            .chain((0..MAX_WITHDRAWN + 10).map(|index| format!("team:{index}")))
            .collect();
        let taken = bounded(ids);
        assert_eq!(taken.len(), MAX_WITHDRAWN);
        assert!(taken.iter().all(|id| id.starts_with("team:")));
    }

    #[test]
    fn the_receipt_reads_as_the_renderer_expects() {
        let receipt = NotificationWithdrawReceipt {
            supported: false,
            withdrawn: 0,
        };
        assert_eq!(
            serde_json::to_value(receipt).expect("receipt"),
            serde_json::json!({ "supported": false, "withdrawn": 0 })
        );
    }
}
