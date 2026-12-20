//! A pick of a Codex Chat's model and effort, taken with its next turn, and
//! what Codex says its thread runs at, which tells the pick took (#2718).
//! `scripts/qa/codex-turn-settings.mjs` asks a real Codex for both each day.

use std::sync::{Mutex as SyncMutex, MutexGuard, PoisonError};

use dure_provider_profile::transcript::{TranscriptRoots, read_session_settings_roots};

use super::*;

/// The timeline evidence of what a Codex thread runs at. Only a backend that
/// takes a pick with the next turn writes it, so a composer that finds it
/// offers a pick during a turn and shows one waiting until Codex runs it
/// (`observedTurnSettings` in `src/lib/agents/chat/observedRuntimeFacts.ts`).
/// It is written as news comes and again at each turn's end, so the newest
/// stays among the rows a composer holds.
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

    /// From `thread/settings/updated`, which Codex sends from 0.179 on. A
    /// turn in plan mode runs at its own effort, so it says nothing of a pick.
    fn from_settings_update(params: &Value) -> Option<Self> {
        let settings = params.get("threadSettings")?;
        if settings
            .pointer("/collaborationMode/mode")
            .and_then(Value::as_str)
            == Some("plan")
        {
            return None;
        }
        Self::named(
            setting(settings.get("model")),
            setting(settings.get("effort")),
        )
    }

    fn named(model: Option<String>, effort: Option<String>) -> Option<Self> {
        (model.is_some() || effort.is_some()).then_some(Self { model, effort })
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

    /// At a turn's end, what it ran at: as its rollout records it when the
    /// turn should have run at settings Codex had not said it runs, else
    /// as Codex last said. Written even when it is no news.
    pub(super) async fn turn_end_settings_mutation(
        &self,
        observed_at_ms: i64,
    ) -> Result<Option<AgentTimelineMutationV1>, AgentProviderCommandErrorV1> {
        let observed = match self.recorded_turn_settings().await {
            Some(recorded) => Some(recorded),
            None => locked(&self.thread_settings).clone(),
        };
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
            "turn-settings",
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

    /// What `thread/settings/updated` says the thread runs at.
    pub(super) fn settings_update_mutation(
        &self,
        params: &Value,
        observed_at_ms: i64,
    ) -> Result<Option<AgentTimelineMutationV1>, AgentProviderCommandErrorV1> {
        self.thread_settings_mutation(
            CodexThreadSettings::from_settings_update(params),
            observed_at_ms,
        )
    }

    /// What the turn ran at, as Codex's rollout records it, when it should
    /// have run at settings other than the ones Codex last said: every Codex
    /// records it, 0.128 sends no `thread/settings/updated`. Otherwise the
    /// rollout isn't read.
    async fn recorded_turn_settings(&self) -> Option<CodexThreadSettings> {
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
    fn a_settings_update_says_what_the_thread_runs_at_outside_plan_mode() {
        let update = |mode: &str| {
            json!({
                "threadId": "thread-1",
                "threadSettings": {
                    "model": "gpt-5.4",
                    "effort": "high",
                    "collaborationMode": { "mode": mode, "settings": { "reasoning_effort": "medium" } },
                },
            })
        };

        assert_eq!(
            CodexThreadSettings::from_settings_update(&update("default")),
            Some(CodexThreadSettings {
                model: Some("gpt-5.4".into()),
                effort: Some("high".into()),
            })
        );
        assert_eq!(
            CodexThreadSettings::from_settings_update(&update("plan")),
            None
        );
        assert_eq!(
            CodexThreadSettings::from_thread_answer(
                &json!({ "model": null, "reasoningEffort": " " })
            ),
            None
        );
    }
}
