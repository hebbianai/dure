//! Both desktop click handlers keep activations here until the window that
//! can open them asks. The Tauri event only wakes the renderer.

use crate::desktop_notification::{NotificationActivation, NotificationTarget};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const MAX_ACTIVATIONS: usize = 64;
pub(crate) const MAX_ROUTE_FIELD_BYTES: usize = 512;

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

pub(crate) fn next_activation_id(event_id: Option<&str>) -> String {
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

#[cfg(any(target_os = "macos", windows))]
pub(crate) use live::{record_activation, register_app_handle, take_activation};

#[cfg(any(target_os = "macos", windows))]
mod live {
    use super::*;
    use std::sync::{Mutex, OnceLock};
    use tauri::{Emitter, Manager};

    const ACTIVATION_EVENT: &str = "notification:activation-available";

    fn activation_queue() -> &'static Mutex<ActivationQueue> {
        static QUEUE: OnceLock<Mutex<ActivationQueue>> = OnceLock::new();
        QUEUE.get_or_init(|| Mutex::new(ActivationQueue::default()))
    }

    fn app_handle() -> &'static OnceLock<tauri::AppHandle> {
        static APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();
        &APP_HANDLE
    }

    pub(crate) fn register_app_handle(app: &tauri::AppHandle) {
        let _ = app_handle().set(app.clone());
    }

    pub(crate) fn take_activation(window_label: &str) -> Option<NotificationActivation> {
        activation_queue()
            .lock()
            .ok()
            .and_then(|mut queue| queue.pop_for_window(window_label, window_gone))
    }

    /// Whether no window of `label` is open now. Without the app, nothing is
    /// known to be gone.
    fn window_gone(label: &str) -> bool {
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
        if !queued {
            return;
        }
        let Some(app) = app_handle().get() else {
            return;
        };
        let notify = move || {
            #[cfg(windows)]
            {
                use crate::full_window::{reopen_main, OpenedWindows, MAIN_WINDOW_LABEL};

                // A live torn-out window brings itself forward when it takes
                // the click. Leave an orphaned message to any open window.
                let gone = window_gone(&owner);
                if (owner == MAIN_WINDOW_LABEL && (!gone || !any_window))
                    || (gone && app.state::<OpenedWindows>().any_open().is_none())
                {
                    reopen_main(app);
                }
            }
            // Its window is gone: every window hears of it, and the first that
            // asks opens it.
            let _ = if any_window && window_gone(&owner) {
                app.emit(ACTIVATION_EVENT, ())
            } else {
                app.emit_to(owner, ACTIVATION_EVENT, ())
            };
        };
        #[cfg(windows)]
        let _ = app.run_on_main_thread(notify);
        #[cfg(target_os = "macos")]
        notify();
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use crate::desktop_notification::{
        NotificationConversationTarget, NotificationPaneTarget, NotificationWorkPlace,
        NotificationWorkTarget,
    };

    pub(crate) fn pane() -> NotificationPaneTarget {
        NotificationPaneTarget {
            window_label: Some("main".to_string()),
            desktop_id: "desktop-b".to_string(),
            panel_id: "agent:codex".to_string(),
            work: None,
            agent: None,
        }
    }

    pub(crate) fn target() -> NotificationTarget {
        NotificationTarget::Pane(pane())
    }

    pub(crate) fn message(window_label: Option<&str>) -> NotificationTarget {
        NotificationTarget::Conversation(NotificationConversationTarget {
            window_label: window_label.map(str::to_owned),
            organization: "org-harbor".to_string(),
            conversation: "cnv-plans".to_string(),
            seq: 12,
            thread: Some(9),
        })
    }

    pub(crate) fn work(window_label: Option<&str>) -> NotificationTarget {
        NotificationTarget::Work(NotificationWorkTarget {
            window_label: window_label.map(str::to_owned),
            place: Some(NotificationWorkPlace {
                organization: "org-personal".to_string(),
                conversation: "cnv-agent".to_string(),
            }),
            agent: None,
        })
    }

    pub(crate) fn activation(id: &str, target: NotificationTarget) -> NotificationActivation {
        NotificationActivation {
            activation_id: id.to_string(),
            target,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;
    use crate::desktop_notification::NotificationPaneTarget;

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
    fn work_falls_back_only_after_its_window_closes() {
        let mut queue = ActivationQueue::default();
        let click = activation("work", work(Some("win-1-0")));
        queue.push(click.clone());
        assert!(queue.pop_for_window("main", |_| false).is_none());
        assert_eq!(
            queue.pop_for_window("main", |owner| owner == "win-1-0"),
            Some(click)
        );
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
}
