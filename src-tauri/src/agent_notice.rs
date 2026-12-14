//! Admission for `dure notify`: the one owner of a notice's admission in the
//! app. The text rules are the protocol's (`dure_hub_protocol::notice`) and
//! each sender's budget is the hub's (`dure_phone_hub::notice`). The CLI checks
//! the same rules so a mistake is reported at once; this check is the
//! authoritative one. The limiter lives for the app process, so reloading the
//! WebView does not reset it.
//!
//! A sender is self-declared within the same OS user, as with `dure send`:
//! the WebView names it by the agent's seat key, or `person` for a command run
//! outside an agent.

use std::sync::Mutex;
use std::time::Instant;

use dure_hub_protocol::notice::{check_notice_text, NoticeTextRefusal};
use dure_phone_hub::notice::SenderBudgets;
use serde::Serialize;

const MAX_SENDER_CHARACTERS: usize = 512;

/// The outcome of asking to send one notice.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoticeAdmission {
    /// The notice may be shown; `notice` is its opaque identity.
    Admitted { notice: String },
    /// The sender spent its budget, or too many others have one; nothing is
    /// shown.
    RateLimited { retry_after_ms: u64 },
    /// The text breaks a rule; nothing is shown and no budget is spent.
    Invalid { reason: NoticeTextRefusal },
}

fn valid_sender(sender: &str) -> bool {
    !sender.trim().is_empty()
        && sender.chars().count() <= MAX_SENDER_CHARACTERS
        && !sender.chars().any(char::is_control)
}

/// Every sender's budget for the app process.
#[derive(Default)]
pub struct AgentNoticeLimiter {
    senders: Mutex<SenderBudgets>,
}

impl AgentNoticeLimiter {
    /// Admits one notice from `sender` at `now`. Invalid text spends nothing.
    pub fn admit(&self, sender: &str, text: &str, now: Instant) -> Result<NoticeAdmission, String> {
        if !valid_sender(sender) {
            return Err("The notice sender is invalid".into());
        }
        if let Err(reason) = check_notice_text(text) {
            return Ok(NoticeAdmission::Invalid { reason });
        }
        let mut senders = self
            .senders
            .lock()
            .map_err(|_| "The notice limiter is unavailable".to_string())?;
        if let Err(wait) = senders.spend(sender, now) {
            let retry_after_ms = u64::try_from(wait.as_millis().max(1)).unwrap_or(u64::MAX);
            return Ok(NoticeAdmission::RateLimited { retry_after_ms });
        }
        let notice = crate::random_token::gen_token().map_err(|error| error.to_string())?;
        Ok(NoticeAdmission::Admitted {
            notice: format!("n.{notice}"),
        })
    }
}

#[tauri::command]
pub fn agent_notice_admit(
    limiter: tauri::State<'_, AgentNoticeLimiter>,
    sender: String,
    text: String,
) -> Result<NoticeAdmission, String> {
    limiter.admit(&sender, &text, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Today's numbers, pinned here so the shared budget cannot change them
    /// unnoticed.
    const REFILL_INTERVAL: Duration = Duration::from_secs(20);
    const HOURLY_LIMIT: usize = 30;
    const HOUR: Duration = Duration::from_secs(60 * 60);

    fn admitted(outcome: &NoticeAdmission) -> bool {
        matches!(outcome, NoticeAdmission::Admitted { .. })
    }

    fn retry_after(outcome: &NoticeAdmission) -> Option<u64> {
        match outcome {
            NoticeAdmission::RateLimited { retry_after_ms } => Some(*retry_after_ms),
            _ => None,
        }
    }

    #[test]
    fn a_text_the_rules_refuse_is_invalid() {
        let limiter = AgentNoticeLimiter::default();
        assert_eq!(
            limiter
                .admit("seat-a", "rm -rf\u{202E}gpj.exe", Instant::now())
                .unwrap(),
            NoticeAdmission::Invalid {
                reason: NoticeTextRefusal::FormatCharacter
            }
        );
    }

    #[test]
    fn a_new_sender_waits_while_two_hundred_and_fifty_six_others_have_budgets() {
        let limiter = AgentNoticeLimiter::default();
        let start = Instant::now();
        for sender in 0..256 {
            assert!(admitted(
                &limiter
                    .admit(&format!("seat-{sender}"), "hi", start)
                    .unwrap()
            ));
        }
        assert_eq!(
            retry_after(&limiter.admit("person", "hi", start).unwrap()),
            Some(3_600_000)
        );
        assert!(admitted(&limiter.admit("seat-0", "hi", start).unwrap()));
    }

    #[test]
    fn a_burst_of_three_then_one_every_twenty_seconds() {
        let limiter = AgentNoticeLimiter::default();
        let start = Instant::now();
        for _ in 0..3 {
            assert!(admitted(&limiter.admit("seat-a", "hi", start).unwrap()));
        }
        let fourth = limiter.admit("seat-a", "hi", start).unwrap();
        assert_eq!(retry_after(&fourth), Some(20_000));
        // Another sender has its own budget.
        assert!(admitted(&limiter.admit("person", "hi", start).unwrap()));
        let later = start + Duration::from_secs(19);
        assert_eq!(
            retry_after(&limiter.admit("seat-a", "hi", later).unwrap()),
            Some(1_000)
        );
        let refilled = start + Duration::from_secs(20);
        assert!(admitted(&limiter.admit("seat-a", "hi", refilled).unwrap()));
        assert_eq!(
            retry_after(&limiter.admit("seat-a", "hi", refilled).unwrap()),
            Some(20_000)
        );
    }

    #[test]
    fn invalid_text_spends_no_budget() {
        let limiter = AgentNoticeLimiter::default();
        let now = Instant::now();
        for _ in 0..5 {
            assert_eq!(
                limiter.admit("seat-a", "", now).unwrap(),
                NoticeAdmission::Invalid {
                    reason: NoticeTextRefusal::Empty
                }
            );
        }
        for _ in 0..3 {
            assert!(admitted(&limiter.admit("seat-a", "hi", now).unwrap()));
        }
        assert!(limiter.admit("", "hi", now).is_err());
        assert!(limiter.admit("seat\u{1b}", "hi", now).is_err());
    }

    #[test]
    fn no_sender_exceeds_thirty_an_hour() {
        let limiter = AgentNoticeLimiter::default();
        let start = Instant::now();
        // One attempt each time a token is earned: only the hour cap refuses.
        let sent = (0..40u32)
            .filter(|step| {
                let at = start + REFILL_INTERVAL * *step;
                admitted(&limiter.admit("seat-a", "hi", at).unwrap())
            })
            .count();
        assert_eq!(sent, HOURLY_LIMIT);
        let capped = limiter.admit("seat-a", "hi", start + Duration::from_secs(800));
        assert_eq!(retry_after(&capped.unwrap()), Some((3_600 - 800) * 1_000));
        // The first notice leaves the window an hour after it was sent.
        assert!(admitted(
            &limiter.admit("seat-a", "hi", start + HOUR).unwrap()
        ));
    }

    #[test]
    fn a_notice_identity_is_opaque_and_unique() {
        let limiter = AgentNoticeLimiter::default();
        let now = Instant::now();
        let ids: Vec<String> = (0..3)
            .map(|_| match limiter.admit("seat-a", "hi", now).unwrap() {
                NoticeAdmission::Admitted { notice } => notice,
                other => panic!("{other:?}"),
            })
            .collect();
        for id in &ids {
            assert!(id.starts_with("n."));
            assert_eq!(id.len(), 34);
            assert!(id[2..].chars().all(|c| c.is_ascii_hexdigit()));
        }
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn admission_serializes_as_the_webview_reads_it() {
        assert_eq!(
            serde_json::to_value(NoticeAdmission::RateLimited {
                retry_after_ms: 20_000
            })
            .unwrap(),
            serde_json::json!({ "outcome": "rate_limited", "retryAfterMs": 20_000 })
        );
        assert_eq!(
            serde_json::to_value(NoticeAdmission::Invalid {
                reason: NoticeTextRefusal::FormatCharacter
            })
            .unwrap(),
            serde_json::json!({ "outcome": "invalid", "reason": "format_character" })
        );
        assert_eq!(
            serde_json::to_value(NoticeAdmission::Admitted {
                notice: "n.0".into()
            })
            .unwrap(),
            serde_json::json!({ "outcome": "admitted", "notice": "n.0" })
        );
    }
}
