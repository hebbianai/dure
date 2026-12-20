//! A pick of a Codex Chat's model and effort, taken with its next turn, and
//! what Codex ran its turns at, which tells the pick took (#2718). Codex says
//! it in its answer to `thread/start` and `thread/resume`, and records each
//! turn's in its rollout by the turn's end; it sends a client of Dure's
//! handshake no notice of it. `scripts/qa/codex-turn-settings.mjs` asks a
//! real Codex for both each day.

use std::sync::{Mutex as SyncMutex, MutexGuard, PoisonError};

use dure_provider_profile::transcript::{TranscriptRoots, read_session_settings_roots};

use super::*;

/// The timeline evidence of what a Codex thread runs at. Only a backend that
/// takes a pick with the next turn writes it, so a composer that finds it
/// offers a pick during a turn and shows one waiting until Codex runs it
/// (`observedTurnSettings` in `src/lib/agents/chat/observedRuntimeFacts.ts`).
/// It is written when a thread starts and again at each turn's end, so the
/// newest stays among the rows a composer holds.
pub(super) const TURN_SETTINGS_EVIDENCE_KIND: &str = "turn_settings";

/// The model and effort a Codex thread runs at, as Codex spells them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct CodexThreadSettings {
    model: Option<String>,
    effort: Option<String>,
}

impl CodexThreadSettings {
    /// From the answer to `thread/start` or `thread/resume`.
    pub(crate) fn from_thread_answer(answer: &Value) -> Option<Self> {
        Self::named(
            setting(answer.get("model")),
            setting(answer.get("reasoningEffort")),
        )
    }

    fn named(model: Option<String>, effort: Option<String>) -> Option<Self> {
        (model.is_some() || effort.is_some()).then_some(Self { model, effort })
    }

    /// The key of the evidence that a thread runs at these: two values seen
    /// in the same millisecond are two rows, and one seen twice is one.
    fn evidence_key(&self) -> String {
        json!(["turn-settings", self.model, self.effort]).to_string()
    }

    /// Whether `settings` names a model or effort other than these.
    fn differs_from(&self, settings: &ProviderTurnSettings) -> bool {
        settings
            .model
            .as_ref()
            .is_some_and(|model| self.model.as_deref() != Some(model.as_str()))
            || settings
                .effort
                .as_ref()
                .is_some_and(|effort| self.effort.as_deref() != Some(effort.as_str()))
    }
}

fn setting(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|setting| !setting.is_empty())
        .map(str::to_owned)
}

fn locked<T>(mutex: &SyncMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<S> CodexTimelineBridge<S>
where
    S: AgentTimelineStore + 'static,
{
    /// What the next turn starts with.
    pub(super) fn turn_settings(&self) -> ProviderTurnSettings {
        locked(&self.settings).clone()
    }

    /// Starts every later turn with `settings`. A turn that runs now keeps
    /// what it started with.
    pub(crate) fn set_turn_settings(&self, settings: &ProviderTurnSettings) {
        *locked(&self.settings) = settings.clone();
    }

    /// The evidence that Codex's thread now runs at `observed`, when that
    /// is news.
    pub(super) fn thread_settings_mutation(
        &self,
        observed: Option<CodexThreadSettings>,
        observed_at_ms: i64,
    ) -> Result<Option<AgentTimelineMutationV1>, AgentProviderCommandErrorV1> {
        self.settings_evidence(observed, false, observed_at_ms)
    }

    /// At a turn's end, what it ran at: `recorded` in its rollout
    /// ([`Self::recorded_turn_settings`]), else what Codex last said. Written
    /// even when it is no news.
    pub(super) fn turn_end_settings_mutation(
        &self,
        recorded: Option<CodexThreadSettings>,
        observed_at_ms: i64,
    ) -> Result<Option<AgentTimelineMutationV1>, AgentProviderCommandErrorV1> {
        let observed = recorded.or_else(|| locked(&self.thread_settings).clone());
        self.settings_evidence(observed, true, observed_at_ms)
    }

    fn settings_evidence(
        &self,
        observed: Option<CodexThreadSettings>,
        repeat: bool,
        observed_at_ms: i64,
    ) -> Result<Option<AgentTimelineMutationV1>, AgentProviderCommandErrorV1> {
        let Some(observed) = observed else {
            return Ok(None);
        };
        {
            let mut last = locked(&self.thread_settings);
            if !repeat && last.as_ref() == Some(&observed) {
                return Ok(None);
            }
            *last = Some(observed.clone());
        }
        let item = self.item(
            &observed.evidence_key(),
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.codex".into(),
                kind: TURN_SETTINGS_EVIDENCE_KIND.into(),
                value: json!({ "model": observed.model, "effort": observed.effort }),
            },
            None,
            None,
            None,
            observed_at_ms,
        )?;
        Ok(Some(AgentTimelineMutationV1::Append { item }))
    }

    /// What the turn that ends ran at, as Codex's rollout records it, when
    /// it should have run at settings other than the ones Codex last said.
    /// Otherwise the rollout isn't read.
    pub(super) async fn recorded_turn_settings(&self) -> Option<CodexThreadSettings> {
        let unconfirmed = locked(&self.thread_settings)
            .as_ref()
            .is_none_or(|observed| observed.differs_from(&self.turn_settings()));
        if !unconfirmed {
            return None;
        }
        let home = self.provider_home.clone()?;
        let thread_id = self.thread_id.clone();
        let recorded = tokio::task::spawn_blocking(move || {
            read_session_settings_roots(
                &TranscriptRoots::in_state_directory(&home),
                "codex",
                &thread_id,
            )
        })
        .await
        .ok()?
        .ok()?;
        CodexThreadSettings::named(recorded.model, recorded.effort)
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderPermissionModeV1,
    };

    use super::*;

    fn picked(model: Option<&str>, effort: Option<&str>) -> ProviderTurnSettings {
        ProviderTurnSettings::new(
            ProviderPermissionModeV1::Default,
            model.map(|model| AgentSpawnModelSelectionV1::parse(model).unwrap()),
            effort.map(|effort| AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
        )
    }

    #[test]
    fn a_thread_runs_a_pick_when_it_runs_every_value_the_pick_names() {
        let running = CodexThreadSettings::from_thread_answer(
            &json!({ "model": "gpt-5.4", "reasoningEffort": "high" }),
        )
        .unwrap();

        assert!(!running.differs_from(&picked(Some("gpt-5.4"), Some("high"))));
        assert!(
            !running.differs_from(&picked(None, Some("high"))),
            "Auto names nothing"
        );
        assert!(running.differs_from(&picked(Some("gpt-5.5"), Some("high"))));
        assert!(running.differs_from(&picked(Some("gpt-5.4"), Some("low"))));
    }

    #[test]
    fn a_thread_answer_that_names_nothing_says_nothing() {
        assert_eq!(
            CodexThreadSettings::from_thread_answer(
                &json!({ "model": null, "reasoningEffort": " " })
            ),
            None
        );
    }

    #[test]
    fn two_values_are_two_pieces_of_evidence_and_one_value_is_one() {
        let at = |model: &str, effort: &str| {
            CodexThreadSettings::named(Some(model.into()), Some(effort.into()))
                .unwrap()
                .evidence_key()
        };

        assert_ne!(at("gpt-5.4", "high"), at("gpt-5.4", "low"));
        assert_ne!(at("gpt-5.4", "high"), at("gpt-5.5", "high"));
        assert_eq!(at("gpt-5.4", "high"), at("gpt-5.4", "high"));
    }
}
