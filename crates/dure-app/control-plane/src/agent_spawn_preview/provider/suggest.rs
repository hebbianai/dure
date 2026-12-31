//! What Auto would pick for a person's own new local or remote agent.
//! No prompt, idempotency key, workspace or Run is needed to ask.
use dure_app::{
    AgentSpawnEffortSelectionV1, AgentSpawnInteractionPreferenceV1, AgentSpawnModelSelectionV1,
    AgentSpawnPreviewIntentV1, AgentSpawnSendDeliveryV1, ProviderLaunchPermissionOverrideV1,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Weak};
use tokio::sync::{Mutex, OnceCell};
use tokio::time::{Duration, Instant, timeout_at};

use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub(crate) const OPERATION: &str = "agent_spawn.suggest_provider";
const CAPABILITY: &str = "agent_spawn.suggest_provider.v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Settings {
    pub(crate) schema_version: u16,
    #[serde(default)]
    pub(crate) project_id: Option<dure_app::ProjectIdV1>,
    pub(crate) model: Option<AgentSpawnModelSelectionV1>,
    pub(crate) effort: Option<AgentSpawnEffortSelectionV1>,
    pub(crate) interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    pub(crate) send_delivery: Option<AgentSpawnSendDeliveryV1>,
    pub(crate) permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    #[serde(default)]
    pub(crate) has_setup_command: bool,
}

impl From<&AgentSpawnPreviewIntentV1> for Settings {
    fn from(request: &AgentSpawnPreviewIntentV1) -> Self {
        Self {
            schema_version: 1,
            project_id: Some(request.project_id.clone()),
            model: request.model.clone(),
            effort: request.effort.clone(),
            send_delivery: request.send_delivery,
            permission_override: request.permission_override,
            interaction_preference: request.interaction_preference,
            has_setup_command: request.setup_command.is_some(),
        }
    }
}

type Answer = Result<Value, BackendDispatchError>;
// A different kind, override or observed revision is a different question.
type Question = (Settings, Option<super::work::Request>);

/// Only live callers keep their question alive. An equal concurrent caller
/// waits for the same result. When the initializer leaves, another waiter
/// can finish the question. Only independent, bounded login and catalog
/// reads can outlive it. They hold no pending selection or launch.
#[derive(Default)]
pub(crate) struct Queue {
    pending: Mutex<Vec<(Question, Weak<OnceCell<Answer>>)>>,
    active: Mutex<()>,
    pub(super) late: super::lookup::LateChecks,
    pub(super) warmed: Mutex<std::collections::BTreeSet<dure_app::ProviderIdV1>>,
}

impl Queue {
    async fn ask<F: Future<Output = Answer>>(
        &self,
        settings: Question,
        read: impl FnOnce(Question, Instant) -> F,
    ) -> Answer {
        // Waiting for another model consumes the same budget as its checks.
        // The final allocation read may finish after a check times out so a
        // usable answer can still say which login was left out.
        let deadline = Instant::now() + super::CHECK_TIME;
        timeout_at(
            deadline + Duration::from_millis(500),
            self.queued(settings, deadline, read),
        )
        .await
        .unwrap_or_else(|_| Err(BackendDispatchError::deadline_exceeded()))
    }

    async fn queued<F: Future<Output = Answer>>(
        &self,
        settings: Question,
        deadline: Instant,
        read: impl FnOnce(Question, Instant) -> F,
    ) -> Answer {
        let cell = {
            let mut pending = self.pending.lock().await;
            pending.retain(|(_, weak)| weak.strong_count() > 0);
            if let Some(found) = pending
                .iter()
                .find(|(key, _)| *key == settings)
                .and_then(|(_, weak)| weak.upgrade())
            {
                found
            } else {
                let cell = Arc::new(OnceCell::new());
                pending.push((settings.clone(), Arc::downgrade(&cell)));
                cell
            }
        };
        cell.get_or_init(|| async {
            let _guard = timeout_at(deadline, self.active.lock())
                .await
                .map_err(|_| BackendDispatchError::deadline_exceeded())?;
            // A ready lock can win the same poll as its timeout.
            if Instant::now() >= deadline {
                return Err(BackendDispatchError::deadline_exceeded());
            }
            read(settings, deadline).await
        })
        .await
        .clone()
    }
}

pub(crate) async fn read(state: &ServiceState, request: &BackendRequest) -> Answer {
    if !request
        .expected
        .required_capabilities
        .iter()
        .any(|cap| cap == CAPABILITY)
    {
        return Err(BackendDispatchError::terminal(
            "backend_capability_required",
        ));
    }
    let invalid = || BackendDispatchError::terminal("agent_spawn_request_invalid");
    let mut body = request.body.clone();
    if body.get("workLevel").is_some() {
        if !request
            .expected
            .required_capabilities
            .iter()
            .any(|cap| cap == super::work::CAPABILITY)
        {
            return Err(BackendDispatchError::terminal(
                "backend_capability_required",
            ));
        }
        if body["providerId"] != "auto"
            || !body["workLevel"].is_object()
            || body.get("model").is_some()
        {
            return Err(invalid());
        }
        body.as_object_mut()
            .ok_or_else(invalid)?
            .remove("providerId");
    }
    let level = body
        .as_object_mut()
        .and_then(|object| object.remove("workLevel"))
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| invalid())?;
    let mut settings: Settings = serde_json::from_value(body).map_err(|_| invalid())?;
    if settings.schema_version != 1
        || settings.send_delivery.is_some() && settings.interaction_preference.is_none()
    {
        return Err(invalid());
    }
    settings
        .permission_override
        .get_or_insert(ProviderLaunchPermissionOverrideV1::RequireApprovals);
    let project_set = match &settings.project_id {
        Some(project_id) => crate::project_accounts::effective_set_for_project(state, project_id)?,
        None => crate::project_accounts::effective_set_in(&state.home, None)?,
    };
    state
        .provider_suggestions
        .ask(
            (settings, level),
            |(settings, level), deadline| async move {
                let (choice, notice) = super::select(
                    state,
                    settings,
                    None,
                    &project_set,
                    level.as_ref(),
                    deadline,
                )
                .await?;
                let mut result = json!({"schemaVersion":1,"providerId":choice.provider_id,
            "executionProfile":choice.execution_profile,"providerNotice":notice});
                if let Some(work) = notice.get("workLevel") {
                    result["levelRevision"] = work["levelRevision"].clone();
                    result["effort"] = work["effort"].clone();
                }
                if let Some(model) = choice.settings.model {
                    result["model"] = json!(model);
                }
                Ok(result)
            },
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn query(command: bool) -> Question {
        (
            serde_json::from_value(json!({"schemaVersion":1, "hasSetupCommand":command})).unwrap(),
            None,
        )
    }

    #[tokio::test]
    async fn provider_suggestion_combines_only_overlapping_identical_questions() {
        let queue = Queue::default();
        let calls = AtomicUsize::new(0);
        let active = AtomicUsize::new(0);
        let check = |_: Question, _: Instant| async {
            assert_eq!(active.fetch_add(1, Ordering::SeqCst), 0);
            let count = calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(json!(count))
        };
        let (a, b, c) = tokio::join!(
            queue.ask(query(false), check),
            queue.ask(query(false), check),
            queue.ask(query(true), check)
        );
        assert_eq!(a.unwrap(), b.unwrap());
        assert!(c.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(queue.ask(query(false), check).await.unwrap(), 2);
    }

    fn model(value: &str) -> Question {
        (
            serde_json::from_value(json!({"schemaVersion":1,"model":value})).unwrap(),
            None,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn provider_suggestion_expired_and_cancelled_model_changes_never_run() {
        let queue = Queue::default();
        let started = Instant::now();
        let first = queue.ask(model("first"), |_, _| std::future::pending());
        tokio::pin!(first);
        assert!(futures_util::poll!(first.as_mut()).is_pending());
        let skipped = |_: Question, _: Instant| async { panic!("obsolete probe") };
        {
            let obsolete = queue.ask(model("second"), skipped);
            tokio::pin!(obsolete);
            assert!(futures_util::poll!(obsolete.as_mut()).is_pending());
        }
        let expired = queue.ask(model("third"), skipped).await.unwrap_err();
        assert_eq!(expired.code, "backend_request_deadline_exceeded");
        assert_eq!(
            expired.disposition,
            crate::BackendFailureDispositionV1::RetrySame
        );
        assert_eq!(started.elapsed(), super::super::CHECK_TIME);
        assert_eq!(first.await.unwrap_err().code, expired.code);
        assert_eq!(started.elapsed(), Duration::from_secs(2));
        assert_eq!(
            queue
                .ask(model("last"), |_, _| async { Ok(json!(1)) })
                .await
                .unwrap(),
            1
        );
    }

    #[tokio::test(start_paused = true)]
    async fn provider_suggestion_switched_model_uses_only_the_remaining_time() {
        let queue = Queue::default();
        let first = queue.ask(model("first"), |_, _| async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            Ok(json!(1))
        });
        tokio::pin!(first);
        assert!(futures_util::poll!(first.as_mut()).is_pending());
        let second = queue.ask(model("second"), |_, deadline| async move {
            assert_eq!(deadline - Instant::now(), Duration::from_millis(500));
            Ok(json!(2))
        });
        let (one, two) = tokio::join!(first, second);
        assert_eq!(one.unwrap(), 1);
        assert_eq!(two.unwrap(), 2);
    }

    #[tokio::test]
    async fn provider_suggestion_drop_releases_the_program_and_queue() {
        let queue = Queue::default();
        let (send, receive) = tokio::sync::oneshot::channel::<()>();
        {
            let check = queue.ask(query(false), |_, _| async move {
                let _ = receive.await;
                Ok(json!(0))
            });
            tokio::pin!(check);
            assert!(futures_util::poll!(check.as_mut()).is_pending());
        }
        assert!(send.is_closed());
        assert_eq!(
            queue
                .ask(query(false), |_, _| async { Ok(json!(1)) })
                .await
                .unwrap(),
            1
        );
    }
}
