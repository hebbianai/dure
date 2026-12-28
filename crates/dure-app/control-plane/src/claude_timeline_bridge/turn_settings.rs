//! What a Claude Chat ran its turns at, which tells whether a model or effort
//! pick applied without a restart (#2718). Claude Code's `applyFlagSettings`
//! takes effect from its next model call (including mid-turn) without modifying
//! `settings.json`, and each main-thread `assistant` record in Claude's JSONL
//! transcript records `requestedModel` and `effort`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex as SyncMutex, MutexGuard, PoisonError};

use dure_app::{AgentSpawnEffortSelectionV1, ProviderIdV1};
use dure_provider_adapter::native_provider_effort_level;
use serde_json::{Map, Value, json};

/// Shared timeline evidence kind read by `observedTurnSettings` in
/// `src/lib/agents/chat/observedRuntimeFacts.ts`.
pub(super) const TURN_SETTINGS_EVIDENCE_KIND: &str = "turn_settings";

/// Marks a runtime that applies picks on its next model call, including
/// mid-turn, rather than waiting for the next turn.
const TURN_SETTINGS_SCOPE_IN_SESSION: &str = "in_session";

/// The model and effort a Claude Chat runs or starts a turn with.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ClaudeTurnSettings {
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
}

impl ClaudeTurnSettings {
    pub(super) fn named(model: Option<String>, effort: Option<String>) -> Option<Self> {
        let model = normalize(model);
        let effort = normalize(effort);
        (model.is_some() || effort.is_some()).then_some(Self { model, effort })
    }

    pub(super) fn from_payload(payload: &Map<String, Value>) -> Self {
        Self {
            model: setting(payload.get("model")),
            effort: setting(payload.get("effort")),
        }
    }

    pub(super) fn is_named(&self) -> bool {
        self.model.is_some() || self.effort.is_some()
    }

    /// Whether `selected` asks for a model or effort other than what `self`
    /// already ran. Claude aliases (`opus` vs `claude-opus-5-6`) and mapped
    /// effort modes (`ultracode` vs `xhigh`) count as met when they resolve to
    /// the same running value.
    pub(super) fn differs_from_selected(&self, selected: &Self) -> bool {
        let model_differs = selected.model.as_deref().is_some_and(|want| {
            self.model
                .as_deref()
                .is_none_or(|ran| !same_claude_model(want, ran))
        });
        let effort_differs = selected.effort.as_deref().is_some_and(|want| {
            self.effort
                .as_deref()
                .is_none_or(|ran| !same_claude_effort(want, ran))
        });
        model_differs || effort_differs
    }

    pub(super) fn evidence(&self, phase: &str) -> Value {
        json!({
            "phase": phase,
            "model": self.model,
            "effort": self.effort,
            "scope": TURN_SETTINGS_SCOPE_IN_SESSION,
        })
    }
}

const CLAUDE_FAMILIES: [&str; 4] = ["fable", "haiku", "opus", "sonnet"];

fn strip_context_suffix(model: &str) -> &str {
    model.split('[').next().unwrap_or(model)
}

fn dated_release_of(canonical: &str, candidate: &str) -> bool {
    canonical.starts_with("claude-")
        && candidate.strip_prefix(canonical).is_some_and(|rest| {
            rest.strip_prefix('-')
                .is_some_and(|date| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
        })
}

fn same_claude_model(selected: &str, ran: &str) -> bool {
    if selected == ran {
        return true;
    }
    let sel_has_suffix = selected.contains('[');
    let ran_has_suffix = ran.contains('[');
    if sel_has_suffix && ran_has_suffix {
        return false;
    }
    if sel_has_suffix && !ran.starts_with("claude-") {
        return false;
    }
    if ran_has_suffix && !selected.starts_with("claude-") {
        return false;
    }
    let sel = strip_context_suffix(selected);
    let obs = strip_context_suffix(ran);
    if sel == obs {
        return true;
    }
    if CLAUDE_FAMILIES.contains(&sel) {
        return obs.starts_with("claude-") && obs.split('-').any(|part| part == sel);
    }
    if CLAUDE_FAMILIES.contains(&obs) {
        return sel.starts_with("claude-") && sel.split('-').any(|part| part == obs);
    }
    dated_release_of(sel, obs) || dated_release_of(obs, sel)
}

fn same_claude_effort(selected: &str, ran: &str) -> bool {
    selected == ran || claude_effort_level(selected) == claude_effort_level(ran)
}

fn claude_effort_level(effort: &str) -> String {
    let Ok(provider) = ProviderIdV1::new("claude") else {
        return effort.to_owned();
    };
    let Ok(parsed) = AgentSpawnEffortSelectionV1::parse(effort) else {
        return effort.to_owned();
    };
    native_provider_effort_level(&provider, &parsed).to_owned()
}

fn normalize(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn setting(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn locked<T>(mutex: &SyncMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Planned evidence and post-commit tracker update for one provider event.
/// Calling [`Self::apply`] only after the timeline commit succeeds keeps the
/// in-memory tracker aligned with durable state on transient store failures.
pub(super) struct TurnSettingsPlan {
    pub(super) evidence: Option<(&'static str, ClaudeTurnSettings)>,
    update: TrackerUpdate,
}

#[derive(Default)]
struct TrackerUpdate {
    enable: bool,
    provider_session_id: Option<String>,
    last_ran: Option<ClaudeTurnSettings>,
    turn_had_assistant: Option<bool>,
    turn_started_unconfirmed: Option<bool>,
}

impl TurnSettingsPlan {
    pub(super) fn apply(self, tracker: &ClaudeTurnSettingsTracker) {
        if self.update.enable {
            tracker.enable();
        }
        if let Some(session_id) = self.update.provider_session_id {
            tracker.note_provider_session_id(&session_id);
        }
        if let Some(ran) = self.update.last_ran {
            *locked(&tracker.last_ran) = Some(ran);
        }
        if let Some(had_assistant) = self.update.turn_had_assistant {
            tracker
                .turn_had_assistant
                .store(had_assistant, Ordering::Release);
        }
        if let Some(unconfirmed) = self.update.turn_started_unconfirmed {
            tracker
                .turn_started_unconfirmed
                .store(unconfirmed, Ordering::Release);
        }
    }
}

/// Per-Query tracker of Claude's turn-settings evidence on a timeline bridge.
#[derive(Default)]
pub(super) struct ClaudeTurnSettingsTracker {
    enabled: AtomicBool,
    turn_had_assistant: AtomicBool,
    turn_started_unconfirmed: AtomicBool,
    last_ran: SyncMutex<Option<ClaudeTurnSettings>>,
    provider_session_id: SyncMutex<Option<String>>,
}

impl ClaudeTurnSettingsTracker {
    pub(super) fn enable(&self) {
        self.enabled.store(true, Ordering::Release);
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub(super) fn note_provider_session_id(&self, session_id: &str) {
        let trimmed = session_id.trim();
        if !trimmed.is_empty() {
            *locked(&self.provider_session_id) = Some(trimmed.to_owned());
        }
    }

    pub(super) fn provider_session_id(&self) -> Option<String> {
        locked(&self.provider_session_id).clone()
    }

    pub(super) fn should_read_transcript_on_turn_completed(&self) -> bool {
        self.is_enabled() && self.turn_had_assistant.load(Ordering::Acquire)
    }

    pub(super) fn plan(
        &self,
        kind: &str,
        payload: &Map<String, Value>,
        recorded_turn_settings: Option<ClaudeTurnSettings>,
    ) -> TurnSettingsPlan {
        let mut update = TrackerUpdate::default();
        let evidence = match kind {
            "initialized" => {
                update.provider_session_id = setting(payload.get("providerSessionId"));
                if payload.get("takesTurnSettings").and_then(Value::as_bool) == Some(true) {
                    let settings = ClaudeTurnSettings::from_payload(payload);
                    update.enable = true;
                    update.last_ran = Some(settings.clone());
                    Some(("ran", settings))
                } else {
                    None
                }
            }
            "provider_session_initialized" => {
                update.provider_session_id = setting(payload.get("providerSessionId"));
                None
            }
            "assistant_message_completed" => {
                if payload.get("parentToolUseId") == Some(&Value::Null) {
                    update.turn_had_assistant = Some(true);
                }
                None
            }
            "user_message_accepted" | "turn_started" => {
                // Only a new turn start carries `turnSettings`; steers and older
                // SDK hosts omit it, so they never emit `started` or reset
                // `turn_had_assistant`.
                if let Some(ts) = payload.get("turnSettings").and_then(Value::as_object) {
                    update.enable = true;
                    update.turn_had_assistant = Some(false);
                    let started = ClaudeTurnSettings::from_payload(ts);
                    let differs = started.is_named()
                        && locked(&self.last_ran)
                            .as_ref()
                            .is_none_or(|ran| ran.differs_from_selected(&started));
                    update.turn_started_unconfirmed = Some(differs);
                    differs.then_some(("started", started))
                } else {
                    None
                }
            }
            "turn_completed" => {
                let had_assistant = self.turn_had_assistant.load(Ordering::Acquire);
                let started_unconfirmed = self.turn_started_unconfirmed.load(Ordering::Acquire);
                update.turn_had_assistant = Some(false);
                update.turn_started_unconfirmed = Some(false);
                if !self.is_enabled() {
                    None
                } else if had_assistant {
                    let observed = recorded_turn_settings
                        .filter(ClaudeTurnSettings::is_named)
                        .or_else(|| locked(&self.last_ran).clone());
                    if let Some(observed) = observed {
                        update.last_ran = Some(observed.clone());
                        Some(("ran", observed))
                    } else {
                        None
                    }
                } else if started_unconfirmed {
                    // A completed turn with no main-thread assistant message
                    // (for example `/compact`) did not call the model and must
                    // not falsely mark a pending pick as not taken.
                    None
                } else {
                    locked(&self.last_ran).clone().map(|last| ("ran", last))
                }
            }
            "turn_failed" | "provider_turn_failed" => {
                update.turn_had_assistant = Some(false);
                update.turn_started_unconfirmed = Some(false);
                None
            }
            _ => None,
        };
        TurnSettingsPlan { evidence, update }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(model: Option<&str>, effort: Option<&str>) -> ClaudeTurnSettings {
        ClaudeTurnSettings {
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        }
    }

    #[test]
    fn claude_aliases_and_ultracode_count_as_matching_their_recorded_values() {
        let ran = settings(Some("claude-opus-5-6"), Some("xhigh"));
        assert!(!ran.differs_from_selected(&settings(Some("opus"), Some("xhigh"))));
        assert!(!ran.differs_from_selected(&settings(Some("opus[1m]"), Some("ultracode"))));
        assert!(!ran.differs_from_selected(&settings(None, Some("ultracode"))));
        assert!(ran.differs_from_selected(&settings(Some("sonnet"), Some("xhigh"))));
        assert!(ran.differs_from_selected(&settings(Some("opus"), Some("high"))));
        assert!(ran.differs_from_selected(&settings(Some("opus"), Some("max"))));
        assert!(
            settings(Some("opus[1m]"), None).differs_from_selected(&settings(Some("opus"), None))
        );
        assert!(
            settings(Some("opus"), None).differs_from_selected(&settings(Some("opus[1m]"), None))
        );
    }

    #[test]
    fn tracker_emits_ran_on_init_started_on_pick_and_confirms_at_turn_end() {
        let tracker = ClaudeTurnSettingsTracker::default();
        let init_payload = json!({
            "providerSessionId": "sess-1",
            "takesTurnSettings": true,
            "model": "opus",
            "effort": "low",
        });
        let init_plan = tracker.plan("initialized", init_payload.as_object().unwrap(), None);
        assert_eq!(
            init_plan.evidence,
            Some(("ran", settings(Some("opus"), Some("low"))))
        );
        init_plan.apply(&tracker);

        // Unchanged turn start emits no `started`.
        let unchanged = json!({
            "clientMessageId": "m1",
            "turnSettings": { "model": "opus", "effort": "low" },
        });
        let unchanged_plan = tracker.plan(
            "user_message_accepted",
            unchanged.as_object().unwrap(),
            None,
        );
        assert_eq!(unchanged_plan.evidence, None);
        unchanged_plan.apply(&tracker);

        // Picked turn start emits `started`.
        let picked = json!({
            "clientMessageId": "m2",
            "turnSettings": { "model": "sonnet", "effort": "ultracode" },
        });
        let picked_plan = tracker.plan("user_message_accepted", picked.as_object().unwrap(), None);
        assert_eq!(
            picked_plan.evidence,
            Some(("started", settings(Some("sonnet"), Some("ultracode"))))
        );
        picked_plan.apply(&tracker);

        // Main-thread assistant reply marks turn as having called the model.
        let assistant = json!({ "parentToolUseId": null });
        tracker
            .plan(
                "assistant_message_completed",
                assistant.as_object().unwrap(),
                None,
            )
            .apply(&tracker);
        assert!(tracker.should_read_transcript_on_turn_completed());

        // Turn completion records the resolved model and mapped effort.
        let end_plan = tracker.plan(
            "turn_completed",
            json!({ "clientMessageId": "m2" }).as_object().unwrap(),
            Some(settings(Some("claude-sonnet-5-6"), Some("xhigh"))),
        );
        assert_eq!(
            end_plan.evidence,
            Some(("ran", settings(Some("claude-sonnet-5-6"), Some("xhigh"))))
        );
        end_plan.apply(&tracker);

        // Subsequent turn at the same alias + ultracode no longer differs.
        let again = tracker.plan("user_message_accepted", picked.as_object().unwrap(), None);
        assert_eq!(again.evidence, None);
    }

    #[test]
    fn empty_completed_turn_does_not_falsely_refute_an_unconfirmed_pick() {
        let tracker = ClaudeTurnSettingsTracker::default();
        tracker
            .plan(
                "initialized",
                json!({ "takesTurnSettings": true, "model": "opus", "effort": "low" })
                    .as_object()
                    .unwrap(),
                None,
            )
            .apply(&tracker);
        tracker
            .plan(
                "user_message_accepted",
                json!({
                    "clientMessageId": "m1",
                    "turnSettings": { "model": "sonnet", "effort": "high" },
                })
                .as_object()
                .unwrap(),
                None,
            )
            .apply(&tracker);
        // No `assistant_message_completed` before `turn_completed`.
        let end_plan = tracker.plan(
            "turn_completed",
            json!({ "clientMessageId": "m1" }).as_object().unwrap(),
            None,
        );
        assert_eq!(end_plan.evidence, None);
    }
}
