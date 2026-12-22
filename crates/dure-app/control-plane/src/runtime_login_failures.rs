//! The own login runtime recovery could not reattach a Chat's runtime on
//! (#2662). After a backend restart, recovery reattaches each Chat's exact
//! runtime. When that runtime's own login can't be used (signed out, gone,
//! or no longer the one its binding names), nothing takes the input that
//! waits for it, while its conversation alone still reads as working.
//! Recovery keeps that failure here, for that exact binding, so every reader
//! of the conversation reads such input as waiting on that error
//! (`ConversationActivity::waiting_on_login`).
//!
//! It is kept in memory only and never written to the store. A backend that
//! starts again knows it once its recovery's attach of that runtime, which
//! startup restore makes, fails the same way. A runtime that registers for
//! the conversation clears it, and a binding that changed reads none.
use std::collections::BTreeMap;
use std::sync::Mutex;

use dure_app::{AgentInteractionBindingV1, AgentInteractionSessionIdV1};

/// Why a conversation's exact runtime could not be reattached.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LoginFailure {
    /// The runtime's code for it: one of the closed set a Resume refused for
    /// the same login names as its `reasonCode`
    /// (`cli/lib/contracts/agent-login-failures.mjs`).
    pub(crate) reason_code: String,
    /// The runtime that could not be reattached.
    pub(crate) runtime_generation: String,
}

impl LoginFailure {
    /// What the error attention waits on, as a failed turn's row names a
    /// turn's: the runtime whose login failed. The app and the phone tell a
    /// person of it once by it, and a parent hears of it once.
    pub(crate) fn attention_id(&self) -> String {
        format!("login:{}", self.runtime_generation)
    }
}

struct Kept {
    binding: AgentInteractionBindingV1,
    reason_code: String,
}

/// One failure a conversation at most: the newest for its binding.
#[derive(Default)]
pub(crate) struct LoginFailures(Mutex<BTreeMap<AgentInteractionSessionIdV1, Kept>>);

impl LoginFailures {
    /// Keeps that `binding`'s own login failed, with the runtime's code,
    /// unless `taken` says a runtime has taken the conversation meanwhile;
    /// it is asked under this record's lock, which a registration's
    /// [`Self::forget`] takes after it registered. True when readers read
    /// something new.
    pub(crate) fn keep(
        &self,
        binding: &AgentInteractionBindingV1,
        reason_code: &str,
        taken: impl FnOnce() -> bool,
    ) -> bool {
        let Ok(mut kept) = self.0.lock() else {
            return false;
        };
        let known = kept
            .get(&binding.interaction_session_id)
            .is_some_and(|kept| {
                kept.binding.same_runtime_authority(binding) && kept.reason_code == reason_code
            });
        if known || taken() {
            return false;
        }
        kept.insert(
            binding.interaction_session_id.clone(),
            Kept {
                binding: binding.clone(),
                reason_code: reason_code.to_owned(),
            },
        );
        true
    }

    /// The failure kept for `binding`'s conversation, while `binding` is the
    /// one that failed: a binding that changed since is another runtime.
    pub(crate) fn of(&self, binding: &AgentInteractionBindingV1) -> Option<LoginFailure> {
        let kept = self.0.lock().ok()?;
        let kept = kept
            .get(&binding.interaction_session_id)
            .filter(|kept| kept.binding.same_runtime_authority(binding))?;
        Some(LoginFailure {
            reason_code: kept.reason_code.clone(),
            runtime_generation: kept.binding.runtime.runtime_generation.clone(),
        })
    }

    /// A runtime registered for the conversation: it takes its input now.
    pub(crate) fn forget(&self, interaction_session_id: &AgentInteractionSessionIdV1) {
        if let Ok(mut kept) = self.0.lock() {
            kept.remove(interaction_session_id);
        }
    }
}

/// Whether a runtime's code may go on the wire as a `reasonCode`: at most 64
/// ASCII characters of a code, as a Resume's refusal gives it. The runtime's
/// codes for a login are a closed set that fits; this keeps any other out.
pub(crate) fn wire_reason_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{
        AgentExecutionProfileV1, AgentIdV1, AgentProviderRuntimeFenceV1, AgentTimelineEpochV1,
        ProviderIdV1,
    };

    fn binding(generation: &str) -> AgentInteractionBindingV1 {
        AgentInteractionBindingV1 {
            schema_version: 1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("conversation-1".into()),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: generation.into(),
                provider_epoch: format!("{generation}-epoch"),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    fn failure(generation: &str, code: &str) -> Option<LoginFailure> {
        Some(LoginFailure {
            reason_code: code.into(),
            runtime_generation: generation.into(),
        })
    }

    #[test]
    fn a_failure_is_kept_for_its_exact_binding_until_a_runtime_registers() {
        let failures = LoginFailures::default();
        let failed = binding("runtime-1");
        assert_eq!(failures.of(&failed), None);

        assert!(failures.keep(&failed, "managed_provider_credential_stale", || false));
        assert_eq!(
            failures.of(&failed),
            failure("runtime-1", "managed_provider_credential_stale")
        );
        // The same failure again tells readers nothing new; another code does.
        assert!(!failures.keep(&failed, "managed_provider_credential_stale", || false));
        assert!(failures.keep(&failed, "managed_provider_credential_unavailable", || false));

        // A later revision of the same runtime is the same binding.
        let mut revised = failed.clone();
        revised.binding_revision = 2;
        revised.updated_at_ms = 5;
        assert_eq!(
            failures.of(&revised),
            failure("runtime-1", "managed_provider_credential_unavailable")
        );

        // A binding that changed is another runtime.
        assert_eq!(failures.of(&binding("runtime-2")), None);

        failures.forget(&failed.interaction_session_id);
        assert_eq!(failures.of(&failed), None);
    }

    #[test]
    fn a_runtime_that_took_the_conversation_meanwhile_keeps_none() {
        let failures = LoginFailures::default();
        let failed = binding("runtime-1");
        assert!(!failures.keep(&failed, "managed_provider_credential_stale", || true));
        assert_eq!(failures.of(&failed), None);
    }

    #[test]
    fn only_a_code_goes_on_the_wire() {
        for code in [
            "managed_provider_credential_unavailable",
            "managed_provider_credential_stale",
            "codex_app_server_credential_unavailable",
            "codex_app_server_credential_stale",
            "claude_conversation_credential_unavailable",
            "claude_conversation_credential_stale",
        ] {
            assert!(wire_reason_code(code), "{code}");
        }
        for code in ["", "Signed out", "code\n", &"a".repeat(65)] {
            assert!(!wire_reason_code(code), "{code:?}");
        }
    }
}
