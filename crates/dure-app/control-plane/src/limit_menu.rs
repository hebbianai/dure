//! Dure's own reading of whether a provider's usage-limit menu (Antigravity's
//! "Quota limit reached" menu, #5049) still waits for a reset or may be closed
//! with bare Escape.
//!
//! One owner serves inbox wakes, post-reset account recovery, and Work wait
//! lines. It never infers a reset from terminal output, and never treats a
//! stale pre-stop usage snapshot or an unknown login as a reset:
//! - Any full window covering the running model with `resets_at_ms > now_ms`
//!   keeps the menu waiting and supplies the exact `resets_at_ms` shown to
//!   senders.
//! - Any full window covering the model with no `resets_at_ms` stays unknown.
//! - A full window covering the model whose `resets_at_ms` was still in the
//!   future when the menu appeared (`menu_opened_at_ms < resets_at_ms <= now_ms`)
//!   proves this limit has reset.
//! - A fresh reading captured at least `POST_OPEN_ROOM_GRACE_MS` after the menu
//!   appeared showing `group_has_room(model)` (with no full applicable window)
//!   proves the limit has reset.
//! - An already-recorded episode reset (from recovery or `native_limits`) with
//!   `menu_opened_at_ms < reset <= now_ms` proves the limit has reset when no
//!   newer window contradicts it.

use dure_app::{
    AccountRecoveryCauseV1, AgentIdV1, AgentRecoveryStore as _, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionStore as _, RuntimeKindIdV1, WorkflowSessionGenerationV1,
};

use crate::ServiceState;
use crate::hmux_session_inspection::HmuxSessionInspection;
use crate::provider_login_observation::ProviderLoginObservationV1;

/// Minimum time after the limit menu appeared before a reading that shows room
/// (`group_has_room`) counts as a post-reset reading rather than an in-flight
/// or lagging pre-stop snapshot.
const POST_OPEN_ROOM_GRACE_MS: i64 = 60_000;

/// Maximum age of a reading whose surviving windows show room (`group_has_room`)
/// before it is considered too old to prove a reset without a newer check.
const MAX_FRESH_ROOM_AGE_MS: i64 = 60 * 60_000;

/// What Dure's own usage readings say about an open usage-limit menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LimitMenuResetReading {
    /// Dure's reading shows the limit is still active and resets at
    /// `resets_at_ms` (strictly after `now_ms`).
    Waiting { resets_at_ms: i64 },
    /// Dure's own reading proves the limit that opened this menu has reset.
    Reset,
    /// No reading proves either way (ambient login, no snapshot yet, stale
    /// pre-stop snapshot, or full window with unknown reset). Never press
    /// Escape.
    Unknown,
}

/// Evaluates whether the usage limit behind a menu opened at
/// `menu_opened_at_ms` is still waiting, has reset, or is unknown at `now_ms`.
pub(crate) fn evaluate_reading(
    reading: Option<&ProviderLoginObservationV1>,
    model: Option<&str>,
    menu_opened_at_ms: i64,
    recorded_reset_at_ms: Option<i64>,
    now_ms: i64,
) -> LimitMenuResetReading {
    if let Some(reading) = reading {
        let mut max_active_full_reset: Option<i64> = None;
        let mut saw_post_open_expired_full = false;
        for (_, window) in reading.named_launch_windows(model) {
            if window.used_percent >= 100.0 {
                match window.resets_at_ms {
                    Some(reset) if reset > now_ms => {
                        max_active_full_reset = max_active_full_reset.max(Some(reset));
                    }
                    Some(reset) => {
                        if window.captured_at_ms >= menu_opened_at_ms && reset > menu_opened_at_ms {
                            saw_post_open_expired_full = true;
                        }
                    }
                    None => return LimitMenuResetReading::Unknown,
                }
            }
        }
        if let Some(reset) = max_active_full_reset {
            return LimitMenuResetReading::Waiting {
                resets_at_ms: reset,
            };
        }
        // If any unknown-reset bucket for this model's quota group aged out
        // without a newer reading, surviving sibling windows cannot prove
        // room or reset.
        if group_has_stale_unknown_window(reading, model) {
            return LimitMenuResetReading::Unknown;
        }
        // Antigravity's `antigravity_check` moves expired buckets into
        // `reset_group_windows` once `resetsAt <= now_ms`. A full window
        // captured at/after the menu opened whose reset has now passed proves
        // the limit reset (with no active full window above).
        for window in reset_group_windows_for(reading, model) {
            if window.used_percent >= 100.0
                && window.captured_at_ms >= menu_opened_at_ms
                && window
                    .resets_at_ms
                    .is_some_and(|reset| reset > menu_opened_at_ms && reset <= now_ms)
            {
                saw_post_open_expired_full = true;
            }
        }
        if saw_post_open_expired_full {
            return LimitMenuResetReading::Reset;
        }
        if reading.group_has_room(model)
            && reading.usage.captured_at_ms.is_some_and(|captured| {
                captured >= menu_opened_at_ms.saturating_add(POST_OPEN_ROOM_GRACE_MS)
                    && now_ms.saturating_sub(captured) <= MAX_FRESH_ROOM_AGE_MS
            })
        {
            return LimitMenuResetReading::Reset;
        }
    }
    if let Some(reset) = recorded_reset_at_ms {
        if reset > now_ms {
            return LimitMenuResetReading::Waiting {
                resets_at_ms: reset,
            };
        }
        if reset > menu_opened_at_ms {
            return LimitMenuResetReading::Reset;
        }
    }
    LimitMenuResetReading::Unknown
}

/// Group windows for `model`'s quota group whose `resets_at_ms` has already
/// passed (`resets_at_ms <= observed_at_ms`), preserved from the latest
/// Antigravity snapshot so limit-menu reset checks can verify the reset.
fn reset_group_windows_for(
    reading: &ProviderLoginObservationV1,
    model: Option<&str>,
) -> Vec<dure_provider_profile::login_usage::UsageWindowV1> {
    let Some(group) = reading.quota_group(model) else {
        return Vec::new();
    };
    reading
        .usage
        .reset_group_windows
        .iter()
        .filter(|window| window.group == group)
        .map(|window| window.usage)
        .collect()
}

/// Whether `model`'s quota group had an unknown-reset bucket dropped without a
/// newer reading, so surviving sibling windows cannot prove room.
fn group_has_stale_unknown_window(
    reading: &ProviderLoginObservationV1,
    model: Option<&str>,
) -> bool {
    reading.quota_group(model).is_some_and(|group| {
        reading
            .usage
            .stale_unknown_groups
            .iter()
            .any(|stale| stale == group)
    })
}

/// Reads the limit-menu reset status for a known Agent and its live Hmux
/// observation. Returns `Unknown` if `observed` does not report a limit menu.
pub(crate) async fn status_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: &AgentRuntimeSelectionV1,
    observed: &HmuxSessionInspection,
    recorded_reset_at_ms: Option<i64>,
    now_ms: i64,
) -> LimitMenuResetReading {
    let Some(opened_u64) = observed.limit_menu_since_unix_ms() else {
        state.native_limits.saw_limit_menu(agent_id, None);
        return LimitMenuResetReading::Unknown;
    };
    let Ok(menu_opened_at_ms) = i64::try_from(opened_u64) else {
        return LimitMenuResetReading::Unknown;
    };
    let conversation = observed
        .provider_conversation_identity
        .as_ref()
        .map(|identity| identity.conversation_id.as_str());
    let model =
        crate::agent_runtime_transition_apply::running_model(state, selection, conversation).await;
    let reading = state
        .credential_profiles
        .observe_profile_login(&selection.provider_id, &selection.execution_profile, now_ms)
        .await;
    let recorded_reset_at_ms = match recorded_reset_at_ms {
        Some(reset) => Some(reset),
        None => recorded_episode_reset(state, agent_id, observed, opened_u64).await,
    };
    let status = evaluate_reading(
        reading.as_ref(),
        model.as_deref(),
        menu_opened_at_ms,
        recorded_reset_at_ms,
        now_ms,
    );
    if let LimitMenuResetReading::Waiting { resets_at_ms } = status {
        let from_post_open_reading = reading
            .as_ref()
            .and_then(|reading| reading.usage.captured_at_ms)
            .is_some_and(|captured| captured >= menu_opened_at_ms);
        state.native_limits.note_limit_menu_reset(
            agent_id,
            &observed.terminal_epoch,
            opened_u64,
            resets_at_ms,
            from_post_open_reading,
        );
    }
    status
}

/// Reads the limit-menu reset status for a managed Session generation.
pub(crate) async fn status_for_session(
    state: &ServiceState,
    runtime_kind_id: &RuntimeKindIdV1,
    session: &WorkflowSessionGenerationV1,
    observed: &HmuxSessionInspection,
    now_ms: i64,
) -> LimitMenuResetReading {
    let Ok([owner]) = <[_; 1]>::try_from(
        state
            .store
            .session_binding_authorities(
                runtime_kind_id,
                &session.session_id,
                Some(&session.workspace_id),
                2,
            )
            .await
            .unwrap_or_default(),
    ) else {
        return LimitMenuResetReading::Unknown;
    };
    let Ok(Some(selection)) = state
        .store
        .agent_runtime_selection(&owner.binding.agent_id)
        .await
    else {
        return LimitMenuResetReading::Unknown;
    };
    status_for_agent(
        state,
        &owner.binding.agent_id,
        &selection,
        observed,
        None,
        now_ms,
    )
    .await
}

/// When the limit behind an open usage-limit menu resets, if still in the
/// future, for Work delivery wait lines (`until_ms`).
pub(crate) async fn waiting_reset_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: &AgentRuntimeSelectionV1,
    observed: &HmuxSessionInspection,
    now_ms: i64,
) -> Option<i64> {
    match status_for_agent(state, agent_id, selection, observed, None, now_ms).await {
        LimitMenuResetReading::Waiting { resets_at_ms } => Some(resets_at_ms),
        LimitMenuResetReading::Reset | LimitMenuResetReading::Unknown => None,
    }
}

/// Any reset timestamp already recorded for this open limit menu
/// `(terminal_epoch, since_unix_ms)` or `(terminal_epoch, attention_id)` in
/// `native_limits` or in an active recovery attempt.
async fn recorded_episode_reset(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed: &HmuxSessionInspection,
    since_unix_ms: u64,
) -> Option<i64> {
    if let Some(reset) = state.native_limits.recorded_limit_menu_reset(
        agent_id,
        &observed.terminal_epoch,
        since_unix_ms,
    ) {
        return Some(reset);
    }
    let attention_id = observed.attention_id()?;
    if let Some(reset) =
        state
            .native_limits
            .recorded_reset_for(agent_id, &observed.terminal_epoch, attention_id)
    {
        return Some(reset);
    }
    let attempts = state.store.agent_recovery_attempts(agent_id).await.ok()?;
    attempts
        .into_iter()
        .rev()
        .find_map(|attempt| match attempt {
            dure_app::AgentRecoveryAttemptV1::Native(record)
                if record.native_failure.terminal_epoch == observed.terminal_epoch
                    && record.native_failure.attention_id == attention_id
                    && record.native_failure.reason.account_recovery_cause()
                        == Some(AccountRecoveryCauseV1::Limit) =>
            {
                record.native_failure.limit_resets_at_ms
            }
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::login_usage::{GroupUsageWindowV1, LoginUsageV1, UsageWindowV1};

    fn agy_reading(
        captured_at_ms: i64,
        used_percent: f64,
        resets_at_ms: Option<i64>,
    ) -> ProviderLoginObservationV1 {
        ProviderLoginObservationV1 {
            usage: LoginUsageV1 {
                captured_at_ms: Some(captured_at_ms),
                quota_groups: vec!["Gemini Models".into()],
                group_windows: vec![GroupUsageWindowV1 {
                    group: "Gemini Models".into(),
                    window: "5h".into(),
                    usage: UsageWindowV1 {
                        used_percent,
                        resets_at_ms,
                        captured_at_ms,
                    },
                }],
                ..LoginUsageV1::default()
            },
            ..ProviderLoginObservationV1::default()
        }
    }

    #[test]
    fn active_limit_waits_and_past_reset_proves_reset() {
        let opened = 10_000_000;
        let reset = opened + 30 * 60_000;
        let reading = agy_reading(opened + 60_000, 100.0, Some(reset));

        assert_eq!(
            evaluate_reading(Some(&reading), Some("gemini-neon"), opened, None, reset - 1),
            LimitMenuResetReading::Waiting {
                resets_at_ms: reset
            }
        );
        assert_eq!(
            evaluate_reading(Some(&reading), Some("gemini-neon"), opened, None, reset),
            LimitMenuResetReading::Reset
        );
    }

    #[test]
    fn stale_pre_stop_snapshots_never_prove_reset() {
        let opened = 10_000_000;
        // Room captured 5 minutes before the menu opened.
        let pre_stop_room = agy_reading(opened - 5 * 60_000, 95.0, Some(opened + 60_000));
        assert_eq!(
            evaluate_reading(
                Some(&pre_stop_room),
                Some("gemini-neon"),
                opened,
                None,
                opened + 10_000
            ),
            LimitMenuResetReading::Unknown
        );

        // Room captured right after the menu opened (within grace).
        let lagging_room = agy_reading(opened + POST_OPEN_ROOM_GRACE_MS - 1, 95.0, None);
        assert_eq!(
            evaluate_reading(
                Some(&lagging_room),
                Some("gemini-neon"),
                opened,
                None,
                opened + POST_OPEN_ROOM_GRACE_MS
            ),
            LimitMenuResetReading::Unknown
        );

        // Fresh room captured at/after grace proves reset.
        let fresh_room = agy_reading(opened + POST_OPEN_ROOM_GRACE_MS, 0.0, None);
        assert_eq!(
            evaluate_reading(
                Some(&fresh_room),
                Some("gemini-neon"),
                opened,
                None,
                opened + POST_OPEN_ROOM_GRACE_MS + 1_000
            ),
            LimitMenuResetReading::Reset
        );

        // An old expired full snapshot from before this menu opened never proves reset.
        let yesterday_full = agy_reading(opened - 60 * 60_000, 100.0, Some(opened - 1_000));
        assert_eq!(
            evaluate_reading(
                Some(&yesterday_full),
                Some("gemini-neon"),
                opened,
                None,
                opened + 5_000
            ),
            LimitMenuResetReading::Unknown
        );
    }

    #[test]
    fn full_window_without_reset_or_unknown_login_never_dismisses() {
        let opened = 10_000_000;
        let full_no_reset = agy_reading(opened + 1_000, 100.0, None);
        assert_eq!(
            evaluate_reading(
                Some(&full_no_reset),
                Some("gemini-neon"),
                opened,
                Some(opened + 5_000),
                opened + 10_000
            ),
            LimitMenuResetReading::Unknown
        );
        // Ambient login with no reading and no recorded reset stays unknown.
        let empty = ProviderLoginObservationV1::default();
        assert_eq!(
            evaluate_reading(
                Some(&empty),
                Some("gemini-neon"),
                opened,
                None,
                opened + 10 * 60_000
            ),
            LimitMenuResetReading::Unknown
        );
    }

    #[test]
    fn recorded_episode_reset_counts_when_no_newer_full_window_contradicts_it() {
        let opened = 10_000_000;
        let reset = opened + 20 * 60_000;
        assert_eq!(
            evaluate_reading(None, Some("gemini-neon"), opened, Some(reset), reset - 1),
            LimitMenuResetReading::Waiting {
                resets_at_ms: reset
            }
        );
        assert_eq!(
            evaluate_reading(None, Some("gemini-neon"), opened, Some(reset), reset),
            LimitMenuResetReading::Reset
        );
        // A recorded reset from before this menu opened does not apply.
        assert_eq!(
            evaluate_reading(
                None,
                Some("gemini-neon"),
                opened,
                Some(opened - 1),
                opened + 5_000
            ),
            LimitMenuResetReading::Unknown
        );
    }

    #[test]
    fn stale_unknown_reset_sibling_and_old_room_snapshot_never_prove_reset() {
        let opened = 10_000_000;
        // 5h had unknown reset and aged out while weekly still shows 30% room.
        let mut aged_sibling = agy_reading(opened + 120_000, 30.0, Some(opened + 7 * 86_400_000));
        aged_sibling.usage.stale_unknown_groups = vec!["Gemini Models".into()];
        assert_eq!(
            evaluate_reading(
                Some(&aged_sibling),
                Some("gemini-neon"),
                opened,
                None,
                opened + 6 * 3_600_000
            ),
            LimitMenuResetReading::Unknown
        );

        // A room snapshot older than MAX_FRESH_ROOM_AGE_MS never proves reset.
        let old_room = agy_reading(opened + 120_000, 20.0, None);
        assert_eq!(
            evaluate_reading(
                Some(&old_room),
                Some("gemini-neon"),
                opened,
                None,
                opened + 120_000 + MAX_FRESH_ROOM_AGE_MS + 1
            ),
            LimitMenuResetReading::Unknown
        );
    }

    #[test]
    fn reset_group_window_proves_reset_only_when_captured_after_menu_opened() {
        let opened = 10_000_000;
        let reset = opened + 30 * 60_000;
        let make = |captured_at_ms: i64| ProviderLoginObservationV1 {
            usage: LoginUsageV1 {
                captured_at_ms: Some(captured_at_ms),
                quota_groups: vec!["Gemini Models".into()],
                reset_group_windows: vec![GroupUsageWindowV1 {
                    group: "Gemini Models".into(),
                    window: "5h".into(),
                    usage: UsageWindowV1 {
                        used_percent: 100.0,
                        resets_at_ms: Some(reset),
                        captured_at_ms,
                    },
                }],
                ..LoginUsageV1::default()
            },
            ..ProviderLoginObservationV1::default()
        };

        // Pre-open snapshot with expired 5h window must not prove reset.
        let pre_open = make(opened - 5 * 60_000);
        assert_eq!(
            evaluate_reading(
                Some(&pre_open),
                Some("gemini-neon"),
                opened,
                None,
                reset + 1_000
            ),
            LimitMenuResetReading::Unknown
        );

        // Post-open snapshot whose full window reset proves reset.
        let post_open = make(opened + 60_000);
        assert_eq!(
            evaluate_reading(
                Some(&post_open),
                Some("gemini-neon"),
                opened,
                None,
                reset + 1_000
            ),
            LimitMenuResetReading::Reset
        );
    }
}
