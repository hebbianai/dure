//! Withdrawing a notification this app delivered (#1631): a team chat alert
//! whose message was taken down, deleted or edited is taken off the system's
//! notification list.
//!
//! Only bundled Dure on macOS can: its notification center keeps each
//! request's identifier, remembered here by the exact event id the renderer
//! gave. Elsewhere notifications go through the notification plugin, which
//! keeps no handle to remove one later, so a withdrawal answers that it is
//! unsupported and changes nothing. The event id stays claimed either way: a
//! withdrawn message never alerts again.

use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

/// As many as the exact event dedupe keeps.
const REMEMBERED: usize = 256;
/// The most event ids one withdrawal takes: as many as are remembered.
const MAX_WITHDRAWN: usize = REMEMBERED;
/// The longest event id a withdrawal takes.
const MAX_EVENT_ID_BYTES: usize = 512;

/// The request identifiers of the newest notifications delivered, by event id.
#[derive(Default)]
struct DeliveredNotifications {
    order: VecDeque<String>,
    identifiers: HashMap<String, String>,
    /// Event ids asked back before their notification went out: it never
    /// goes.
    early: VecDeque<String>,
}

impl DeliveredNotifications {
    /// Notes the request a notification goes out as; false when it was
    /// asked back already, and so must not go.
    fn remember(&mut self, event_id: &str, identifier: &str, limit: usize) -> bool {
        if let Some(index) = self.early.iter().position(|early| early == event_id) {
            self.early.remove(index);
            return false;
        }
        if self
            .identifiers
            .insert(event_id.to_string(), identifier.to_string())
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
    fn take(&mut self, event_ids: &[String], limit: usize) -> Vec<String> {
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

impl DeliveredNotifications {
    /// Whether this event is still remembered as this request: not once a
    /// withdrawal took it.
    fn holds(&self, event_id: &str, identifier: &str) -> bool {
        self.identifiers
            .get(event_id)
            .is_some_and(|kept| kept == identifier)
    }
}

fn delivered() -> &'static Mutex<DeliveredNotifications> {
    static DELIVERED: OnceLock<Mutex<DeliveredNotifications>> = OnceLock::new();
    DELIVERED.get_or_init(|| Mutex::new(DeliveredNotifications::default()))
}

/// Notes the request a notification goes out as, before it goes: false
/// when it was asked back already, and so must not go.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn remember_delivered(event_id: &str, identifier: &str) -> bool {
    delivered()
        .lock()
        .expect("delivered notifications lock poisoned")
        .remember(event_id, identifier, REMEMBERED)
}

/// Whether a notification that went out is still remembered: false when a
/// withdrawal took it meanwhile, while macOS was adding it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn still_delivered(event_id: &str, identifier: &str) -> bool {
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

#[cfg(target_os = "macos")]
fn can_withdraw(app: &tauri::AppHandle) -> bool {
    crate::desktop_notification::sends_as_dure_app(app)
}

#[cfg(not(target_os = "macos"))]
fn can_withdraw(_app: &tauri::AppHandle) -> bool {
    false
}

#[cfg(target_os = "macos")]
async fn withdraw_now(identifiers: Vec<String>) -> usize {
    let withdrawn = identifiers.len();
    if withdrawn > 0 {
        let _ = tokio::task::spawn_blocking(move || {
            crate::macos_notification_center::withdraw(&identifiers)
        })
        .await;
    }
    withdrawn
}

#[cfg(not(target_os = "macos"))]
async fn withdraw_now(_identifiers: Vec<String>) -> usize {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivered_notification_is_found_once_by_its_event_id() {
        let mut delivered = DeliveredNotifications::default();
        assert!(delivered.remember("team:a", "dure-target-v2:a", 4));
        assert!(delivered.remember("team:b", "dure-target-v2:b", 4));
        assert_eq!(
            delivered.take(&["team:b".to_string(), "team:unknown".to_string()], 4),
            vec!["dure-target-v2:b".to_string()]
        );
        assert!(delivered.take(&["team:b".to_string()], 4).is_empty());
        assert_eq!(
            delivered.take(&["team:a".to_string()], 4),
            vec!["dure-target-v2:a".to_string()]
        );
        assert!(delivered.order.is_empty());
    }

    #[test]
    fn a_notification_taken_while_it_goes_is_no_longer_held() {
        let mut delivered = DeliveredNotifications::default();
        assert!(delivered.remember("team:d", "dure-target-v2:d", 4));
        assert!(delivered.holds("team:d", "dure-target-v2:d"));
        assert!(!delivered.holds("team:d", "dure-target-v2:other"));
        delivered.take(&["team:d".to_string()], 4);
        assert!(!delivered.holds("team:d", "dure-target-v2:d"));
    }

    #[test]
    fn a_notification_asked_back_before_it_goes_never_goes() {
        let mut delivered = DeliveredNotifications::default();
        assert!(delivered.take(&["team:c".to_string()], 4).is_empty());
        assert!(!delivered.remember("team:c", "dure-target-v2:c", 4));
        // Once: the same event later goes as any other.
        assert!(delivered.remember("team:c", "dure-target-v2:c", 4));
        for index in 0..6 {
            delivered.take(&[format!("team:early-{index}")], 4);
        }
        assert_eq!(delivered.early.len(), 4);
    }

    #[test]
    fn it_remembers_only_the_newest_notifications() {
        let mut delivered = DeliveredNotifications::default();
        for index in 0..6 {
            delivered.remember(&format!("team:{index}"), &format!("id-{index}"), 4);
        }
        assert_eq!(delivered.identifiers.len(), 4);
        assert!(delivered.take(&["team:1".to_string()], 4).is_empty());
        assert_eq!(
            delivered.take(&["team:5".to_string()], 4),
            vec!["id-5".to_string()]
        );
        // The same event again keeps one entry, with its newest request.
        delivered.remember("team:2", "id-2b", 4);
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
