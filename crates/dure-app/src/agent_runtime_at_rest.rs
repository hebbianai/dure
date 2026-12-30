//! A change to a running Agent's account, model or effort, a terminal Agent's
//! move into Chat, or a move to another provider (#2857), that waits until the
//! Agent rests (#3902). The
//! backend keeps at most one per Agent and applies it itself. A newer request
//! replaces it, a stop or a removal deletes it, and it never ends work: it
//! waits for a running turn, background work, an open question and unsent
//! input.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    AgentExecutionProfileV1, AgentIdV1, AgentInteractionProfileV1, AgentRuntimeLaunchSelectionV1,
    AgentRuntimeSelectionV1, AgentRuntimeTransitionEffectAuthorizationV1,
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionRecordV1,
    AgentRuntimeTransitionSupersedeRequestV1, AgentSpawnEffortSelectionV1,
    AgentSpawnModelSelectionV1, DomainStoreErrorV1, DomainStoreFuture, OperationIdV1, ProviderIdV1,
};

/// The longest a change may wait, and how long it waits when its request
/// names no shorter time. The deadline belongs to the change, so a client
/// that is gone can't leave one that applies later than it said.
pub const AGENT_RUNTIME_AT_REST_MAX_WAIT_MS: i64 = 24 * 60 * 60 * 1000;

/// The cause of a change whose deadline passed before its Agent rested.
pub const AGENT_RUNTIME_AT_REST_DEADLINE_PASSED: &str = "deadline_passed";

/// One chosen value. No `id` is the provider's own default.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeAtRestPickV1<T> {
    pub id: Option<T>,
}

/// What the person chose: only the parts they changed. A part left out
/// follows the Agent's selection as it is when the change applies, so a
/// pick made meanwhile is not undone.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeAtRestChoiceV1 {
    /// The Dure account, by its ID alone: the change applies with the login
    /// the account has then, so signing in again does not end the choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AgentRuntimeAtRestPickV1<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<AgentRuntimeAtRestPickV1<AgentSpawnModelSelectionV1>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<AgentRuntimeAtRestPickV1<AgentSpawnEffortSelectionV1>>,
    /// What the Agent becomes: only a terminal Agent's move into Chat. Left
    /// out, it stays what it is when the change applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_profile: Option<AgentInteractionProfileV1>,
    /// The other provider its Agent goes on with (#2857). It stands alone: a
    /// build that doesn't know it finds no choice in the row, and never takes
    /// a model beside it for the provider the Agent has now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_to: Option<AgentRuntimeAtRestMoveV1>,
}

/// A move to another provider, on one of that provider's logins. Its
/// permission mode is worked out when it applies.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeAtRestMoveV1 {
    pub provider_id: ProviderIdV1,
    /// The Dure account there, by its ID alone.
    pub account: AgentRuntimeAtRestPickV1<String>,
}

impl AgentRuntimeAtRestChoiceV1 {
    /// Going on with `provider_id` on `target`, and nothing else.
    #[must_use]
    pub fn moving_to(provider_id: ProviderIdV1, target: &AgentExecutionProfileV1) -> Self {
        Self {
            move_to: Some(AgentRuntimeAtRestMoveV1 {
                provider_id,
                account: AgentRuntimeAtRestPickV1 {
                    id: target.reference_id().map(str::to_owned),
                },
            }),
            ..Self::default()
        }
    }

    /// What a request for `target` as `interaction_profile`, launched with
    /// `launch`, changes of what `source` runs on. A login whose generation
    /// nobody claimed yet is named again by every request for its Agent, to
    /// claim it. That is no choice of its person: the account stays the one
    /// it is, and the request that applies the change claims it then.
    #[must_use]
    pub fn between(
        source: &AgentRuntimeSelectionV1,
        interaction_profile: AgentInteractionProfileV1,
        target: &AgentExecutionProfileV1,
        launch: &AgentRuntimeLaunchSelectionV1,
    ) -> Self {
        Self {
            interaction_profile: (source.interaction_profile != interaction_profile)
                .then_some(interaction_profile),
            account: (source.execution_profile != *target
                && source
                    .execution_profile
                    .unclaimed_reference_id()
                    .is_none_or(|own| target.reference_id() != Some(own)))
            .then(|| AgentRuntimeAtRestPickV1 {
                id: target.reference_id().map(str::to_owned),
            }),
            model: (source.model != launch.model).then(|| AgentRuntimeAtRestPickV1 {
                id: launch.model.clone(),
            }),
            effort: (source.effort != launch.effort).then(|| AgentRuntimeAtRestPickV1 {
                id: launch.effort.clone(),
            }),
            move_to: None,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.account.is_none()
            && self.model.is_none()
            && self.effort.is_none()
            && self.interaction_profile.is_none()
            && self.move_to.is_none()
    }

    /// Whether an Agent that is `interaction_profile` now still has this
    /// choice's move into Chat to make. A change can apply without it:
    /// prompts its Agent scheduled for later hold the move, and only the
    /// move.
    #[must_use]
    pub fn still_moves_from(&self, interaction_profile: AgentInteractionProfileV1) -> bool {
        self.interaction_profile
            .is_some_and(|chosen| chosen != interaction_profile)
    }

    /// The model and effort `source` runs with this choice over them.
    #[must_use]
    pub fn launch_over(&self, source: &AgentRuntimeSelectionV1) -> AgentRuntimeLaunchSelectionV1 {
        AgentRuntimeLaunchSelectionV1 {
            model: self
                .model
                .as_ref()
                .map_or_else(|| source.model.clone(), |pick| pick.id.clone()),
            effort: self
                .effort
                .as_ref()
                .map_or_else(|| source.effort.clone(), |pick| pick.id.clone()),
            permission_mode: None,
        }
    }
}

/// The change an Agent's row holds. It never holds a stop policy, the
/// source's authority, an account's folder, a pane, a credential, or the
/// names of the work it waits on.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeAtRestChangeV1 {
    pub agent_id: AgentIdV1,
    pub change_id: String,
    /// The selection revision the request was asked from.
    pub asked_revision: i64,
    pub choice: AgentRuntimeAtRestChoiceV1,
    /// The person agreed that the accounts share the conversation's folder.
    /// It is checked when asked and again when the change applies.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shares_conversations: bool,
    /// The stop at a limit its Agent is told to go on from once the change
    /// applied, as its person asked with it (#4621). It names that one stop,
    /// so an Agent that worked again since is told nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goes_on_from: Option<String>,
    pub asked_at_ms: i64,
    pub deadline_ms: i64,
    /// Why the change ended without applying. It stays, and is shown, until
    /// a request replaces or removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// How many tries are over: each ended in a journal that did not
    /// commit, or in one that applied all but the move into Chat. Each try
    /// has its own request identity ([`Self::try_identity`]).
    #[serde(default, skip_serializing_if = "no_tries")]
    pub tries: u32,
}

fn no_tries(tries: &u32) -> bool {
    *tries == 0
}

impl AgentRuntimeAtRestChangeV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field: &'static str, reason: &str| DomainStoreErrorV1::InvalidRecord {
            field,
            reason: reason.into(),
        };
        if !valid_change_id(&self.change_id) {
            return Err(invalid("changeId", "must be a change ID"));
        }
        if self.asked_revision < 1 {
            return Err(invalid("askedRevision", "must be positive"));
        }
        if self.choice.is_empty() {
            return Err(invalid("choice", "must change something"));
        }
        let move_to = self.choice.move_to.as_ref();
        if [self.choice.account.as_ref(), move_to.map(|to| &to.account)]
            .into_iter()
            .flatten()
            .filter_map(|pick| pick.id.as_deref())
            .any(|id| id.is_empty() || id.len() > 256)
        {
            return Err(invalid("choice.account", "must name an account"));
        }
        if move_to.is_some()
            && self.choice
                != (AgentRuntimeAtRestChoiceV1 {
                    move_to: move_to.cloned(),
                    ..AgentRuntimeAtRestChoiceV1::default()
                })
        {
            return Err(invalid("choice.moveTo", "must stand alone"));
        }
        // The way back from Chat does not wait. The row could hold it: only
        // this check would change.
        if self
            .choice
            .interaction_profile
            .is_some_and(|profile| profile != AgentInteractionProfileV1::StructuredProtocol)
        {
            return Err(invalid(
                "choice.interactionProfile",
                "must be the move into Chat",
            ));
        }
        if self
            .goes_on_from
            .as_deref()
            .is_some_and(|stop| stop.is_empty() || stop.len() > 1024)
        {
            return Err(invalid("goesOnFrom", "must name a stop"));
        }
        if self.asked_at_ms < 0 {
            return Err(invalid("askedAtMs", "must not be negative"));
        }
        if self.deadline_ms <= self.asked_at_ms
            || self.deadline_ms - self.asked_at_ms > AGENT_RUNTIME_AT_REST_MAX_WAIT_MS
        {
            return Err(invalid("deadlineMs", "must be within a day of the request"));
        }
        if self
            .cause
            .as_deref()
            .is_some_and(|cause| cause.is_empty() || cause.len() > 128)
        {
            return Err(invalid("cause", "must be a cause code"));
        }
        Ok(())
    }

    /// Why the change no longer waits at `now_ms`: its recorded cause, or
    /// its deadline.
    #[must_use]
    pub fn cause_at(&self, now_ms: i64) -> Option<&str> {
        self.cause.as_deref().or_else(|| {
            (now_ms >= self.deadline_ms).then_some(AGENT_RUNTIME_AT_REST_DEADLINE_PASSED)
        })
    }

    /// Whether the change still waits for its Agent to rest.
    #[must_use]
    pub fn waits_at(&self, now_ms: i64) -> bool {
        self.cause_at(now_ms).is_none()
    }

    /// The request identity of the current try.
    pub fn try_identity(&self) -> Result<(OperationIdV1, String), crate::DomainIdErrorV1> {
        crate::agent_runtime_transition_identity(&format!("{}:{}", self.change_id, self.tries))
    }
}

const CHANGE_ID_PREFIX: &str = "at-rest-";

fn valid_change_id(change_id: &str) -> bool {
    change_id
        .strip_prefix(CHANGE_ID_PREFIX)
        .is_some_and(|digest| {
            digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

/// The ID of the change a request asks for. The same request names the same
/// change, and its stored answer is kept under this ID.
#[must_use]
pub fn agent_runtime_at_rest_change_id(attempt_id: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"dure-agent-runtime-at-rest-change/v1\0");
    digest.update((attempt_id.len() as u64).to_be_bytes());
    digest.update(attempt_id.as_bytes());
    format!("{CHANGE_ID_PREFIX}{:x}", digest.finalize())
}

/// Who admitted a transition that stands to a waiting change.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeAtRestEndKindV1 {
    /// A person's change that asked for no wait. Its stop keeps every rule a
    /// change has.
    Immediate,
    /// A request that asked to wait and found its Agent at rest.
    Asked,
    /// The waiting change applies itself. Nobody asked just then.
    Applies,
}

/// How a transition stands to the change its Agent keeps until it rests,
/// written on its journal record: its stop and its commit read it from
/// there alone. A successor carries its predecessor's.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRuntimeAtRestEndV1 {
    /// The waiting change the commit settles in its own transaction: the
    /// one that applies, or the one a newer request replaces. Its row goes,
    /// unless the commit left its move into Chat to wait on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_id: Option<String>,
    pub kind: AgentRuntimeAtRestEndKindV1,
}

impl AgentRuntimeAtRestEndV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let named = match &self.change_id {
            Some(change_id) => valid_change_id(change_id),
            // Only a request that asked to wait may find nothing waiting.
            None => self.kind == AgentRuntimeAtRestEndKindV1::Asked,
        };
        if named {
            Ok(())
        } else {
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "endsAtRest",
                reason: "must name a change".into(),
            })
        }
    }

    /// The transition ends no work: it was asked to wait for its Agent's
    /// rest, so a change that stays on its account goes over no limit at
    /// once past background work and unsent input.
    #[must_use]
    pub fn never_ends_work(&self) -> bool {
        self.kind != AgentRuntimeAtRestEndKindV1::Immediate
    }

    /// Only a source that still runs is taken: nobody asked just then, so
    /// an Agent that ended meanwhile stays ended.
    #[must_use]
    pub fn takes_only_a_running_source(&self) -> bool {
        self.kind == AgentRuntimeAtRestEndKindV1::Applies
    }

    /// Whether the commit removes a change that already ended with a cause.
    /// A change that applies itself does not: what commits then is the way
    /// back after its target failed, and the cause stays to be read.
    #[must_use]
    pub fn removes_an_ended_change(&self) -> bool {
        self.kind != AgentRuntimeAtRestEndKindV1::Applies
    }
}

/// A change to write, with the answer its request gets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentRuntimeAtRestPutV1 {
    pub change: AgentRuntimeAtRestChangeV1,
    /// The change the request was built on. The Agent's row must be that
    /// one, or absent when the request names none, so two clients can't
    /// overwrite each other unseen. A row no client can read counts as
    /// absent: the request replaces it.
    pub replaces: Option<String>,
    pub fingerprint: String,
    /// What keeps the Agent busy now, for the answer alone.
    pub reason_code: String,
}

/// One Agent's row as this build reads it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentRuntimeAtRestRowV1 {
    Change(AgentRuntimeAtRestChangeV1),
    /// A row this build can't read, such as one a newer build wrote. It is
    /// no change here: nothing shows it and nothing tries it. Its ID is read
    /// by itself, so what a person asks next still replaces or removes it,
    /// and is empty when even that can't be read.
    Unread {
        change_id: String,
        error: DomainStoreErrorV1,
    },
}

impl AgentRuntimeAtRestRowV1 {
    #[must_use]
    pub fn change_id(&self) -> &str {
        match self {
            Self::Change(change) => &change.change_id,
            Self::Unread { change_id, .. } => change_id,
        }
    }

    /// The change, if this build reads it.
    #[must_use]
    pub fn into_change(self) -> Option<AgentRuntimeAtRestChangeV1> {
        match self {
            Self::Change(change) => Some(change),
            Self::Unread { .. } => None,
        }
    }
}

pub trait AgentRuntimeAtRestStore: Send + Sync {
    /// The Agent's row, read by itself. One that can't be read is no failure
    /// of the store: it is [`AgentRuntimeAtRestRowV1::Unread`].
    fn agent_runtime_at_rest_row<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentRuntimeAtRestRowV1>>;

    /// Every Agent's change, by Agent. Each row is read by itself: one that
    /// can't be read is its own error, names its Agent and hides no other.
    fn agent_runtime_at_rest_changes(
        &self,
    ) -> DomainStoreFuture<'_, Vec<Result<AgentRuntimeAtRestChangeV1, DomainStoreErrorV1>>>;

    /// Writes `put.change` as its Agent's one change, with the request's
    /// stored answer, in one transaction. The same request reads the change
    /// it wrote before, whatever became of the row since.
    fn put_agent_runtime_at_rest_change<'a>(
        &'a self,
        put: &'a AgentRuntimeAtRestPutV1,
    ) -> DomainStoreFuture<'a, AgentRuntimeAtRestChangeV1>;

    /// Removes the Agent's change if it is `change_id`.
    fn remove_agent_runtime_at_rest_change<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        change_id: &'a str,
    ) -> DomainStoreFuture<'a, bool>;

    /// A try of `change_id` is over, in a journal that did not commit or
    /// one that left its move into Chat to wait on: the next one takes a new
    /// identity.
    fn count_agent_runtime_at_rest_try<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        change_id: &'a str,
    ) -> DomainStoreFuture<'a, ()>;

    /// `change_id` ended without applying, for `cause`. The row stays.
    fn end_agent_runtime_at_rest_change<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        change_id: &'a str,
        cause: &'a str,
    ) -> DomainStoreFuture<'a, ()>;

    /// `admit_agent_runtime_transition`, for a transition whose commit ends
    /// the waiting change `end` names.
    fn admit_agent_runtime_transition_ending_at_rest<'a>(
        &'a self,
        intent: &'a AgentRuntimeTransitionIntentV1,
        end: &'a AgentRuntimeAtRestEndV1,
    ) -> DomainStoreFuture<'a, AgentRuntimeTransitionRecordV1>;

    /// `commit_agent_runtime_transition_in_place`, which removes the change
    /// `end` names with the pick it commits.
    fn commit_agent_runtime_transition_in_place_ending_at_rest<'a>(
        &'a self,
        intent: &'a AgentRuntimeTransitionIntentV1,
        end: &'a AgentRuntimeAtRestEndV1,
    ) -> DomainStoreFuture<'a, AgentRuntimeTransitionRecordV1>;

    /// `supersede_agent_runtime_transition`, whose successor ends the change
    /// `end` names rather than the one the transition it replaces named.
    fn supersede_agent_runtime_transition_ending_at_rest<'a>(
        &'a self,
        request: &'a AgentRuntimeTransitionSupersedeRequestV1,
        end: &'a AgentRuntimeAtRestEndV1,
    ) -> DomainStoreFuture<'a, AgentRuntimeTransitionEffectAuthorizationV1>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change() -> AgentRuntimeAtRestChangeV1 {
        AgentRuntimeAtRestChangeV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            change_id: agent_runtime_at_rest_change_id("request-1"),
            asked_revision: 3,
            choice: AgentRuntimeAtRestChoiceV1 {
                model: Some(AgentRuntimeAtRestPickV1 {
                    id: Some(AgentSpawnModelSelectionV1::parse("sonnet").unwrap()),
                }),
                ..AgentRuntimeAtRestChoiceV1::default()
            },
            shares_conversations: false,
            goes_on_from: None,
            asked_at_ms: 1_000,
            deadline_ms: 1_000 + AGENT_RUNTIME_AT_REST_MAX_WAIT_MS,
            cause: None,
            tries: 0,
        }
    }

    #[test]
    fn a_change_waits_until_its_deadline_or_its_cause() {
        let mut change = change();
        change.validate().unwrap();
        assert!(change.waits_at(change.deadline_ms - 1));
        assert_eq!(
            change.cause_at(change.deadline_ms),
            Some(AGENT_RUNTIME_AT_REST_DEADLINE_PASSED)
        );
        change.cause = Some("credential_profile_not_found".into());
        assert_eq!(change.cause_at(0), Some("credential_profile_not_found"));
    }

    #[test]
    fn a_change_waits_a_day_at_most_and_changes_something() {
        let mut late = change();
        late.deadline_ms += 1;
        assert!(late.validate().is_err());
        let mut nothing = change();
        nothing.choice = AgentRuntimeAtRestChoiceV1::default();
        assert!(nothing.validate().is_err());
    }

    /// Beside another part, a build that doesn't know the move would apply that
    /// part to the provider the Agent has now.
    #[test]
    fn a_move_to_another_provider_stands_alone() {
        let home = AgentExecutionProfileV1::CredentialReference {
            reference_id: "home".into(),
            credential_generation: Some("first".into()),
        };
        let mut change = change();
        let model = change.choice.model.take();
        change.choice =
            AgentRuntimeAtRestChoiceV1::moving_to(ProviderIdV1::new("codex").unwrap(), &home);
        change.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&change.choice).unwrap(),
            serde_json::json!({ "moveTo": { "providerId": "codex", "account": { "id": "home" } } })
        );
        let account = Some(AgentRuntimeAtRestPickV1 { id: None });
        let profile = Some(AgentInteractionProfileV1::StructuredProtocol);
        for beside in [
            AgentRuntimeAtRestChoiceV1 {
                model,
                ..change.choice.clone()
            },
            AgentRuntimeAtRestChoiceV1 {
                effort: Some(AgentRuntimeAtRestPickV1 { id: None }),
                ..change.choice.clone()
            },
            AgentRuntimeAtRestChoiceV1 {
                account,
                ..change.choice.clone()
            },
            AgentRuntimeAtRestChoiceV1 {
                interaction_profile: profile,
                ..change.choice.clone()
            },
        ] {
            let mut change = change.clone();
            change.choice = beside;
            assert!(change.validate().is_err(), "{:?}", change.choice);
        }
        let mut unnamed = change.clone();
        unnamed.choice.move_to.as_mut().unwrap().account.id = Some(String::new());
        assert!(unnamed.validate().is_err());
    }

    #[test]
    fn each_try_has_its_own_identity() {
        let mut change = change();
        let first = change.try_identity().unwrap();
        change.tries = 1;
        let second = change.try_identity().unwrap();
        assert_ne!(first, second);
        assert_eq!(second, change.try_identity().unwrap());
    }

    #[test]
    fn a_mark_names_a_change_unless_its_request_found_none_waiting() {
        use AgentRuntimeAtRestEndKindV1::{Applies, Asked, Immediate};
        for (kind, unnamed_is_valid) in [(Immediate, false), (Asked, true), (Applies, false)] {
            let unnamed = AgentRuntimeAtRestEndV1 {
                change_id: None,
                kind,
            };
            assert_eq!(unnamed.validate().is_ok(), unnamed_is_valid, "{kind:?}");
            let named = AgentRuntimeAtRestEndV1 {
                change_id: Some(agent_runtime_at_rest_change_id("request-1")),
                kind,
            };
            named.validate().unwrap();
            assert_eq!(named.never_ends_work(), kind != Immediate);
            assert_eq!(named.takes_only_a_running_source(), kind == Applies);
            assert_eq!(named.removes_an_ended_change(), kind != Applies);
        }
        let not_a_change = AgentRuntimeAtRestEndV1 {
            change_id: Some("runtime-transition-1".into()),
            kind: Immediate,
        };
        assert!(not_a_change.validate().is_err());
    }

    #[test]
    fn only_the_move_into_chat_changes_what_an_agent_is() {
        use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
        let source = AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: crate::ProviderIdV1::new("codex").unwrap(),
            interaction_profile: NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: crate::ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        };
        let launch = AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: None,
        };
        let asked = |profile| {
            AgentRuntimeAtRestChoiceV1::between(
                &source,
                profile,
                &source.execution_profile,
                &launch,
            )
        };
        assert!(asked(NativeCli).is_empty());
        let moves = asked(StructuredProtocol);
        assert_eq!(
            serde_json::to_value(&moves).unwrap(),
            serde_json::json!({ "interactionProfile": "structured_protocol" })
        );
        // The move alone is a change, and it changes neither model nor effort.
        let mut change = change();
        change.choice = moves.clone();
        change.validate().unwrap();
        assert_eq!(moves.launch_over(&source), launch);
        // The move is still to make until its Agent is a Chat.
        assert!(moves.still_moves_from(NativeCli));
        assert!(!moves.still_moves_from(StructuredProtocol));
        assert!(!asked(NativeCli).still_moves_from(NativeCli));
        // A row keeps no way back.
        change.choice.interaction_profile = Some(NativeCli);
        assert!(change.validate().is_err());
    }

    /// After a resume a runtime's login is known by its account alone, and
    /// every request for its Agent names that account again, to claim the
    /// login. That is not a choice of its person.
    #[test]
    fn naming_the_login_an_agent_runs_on_chooses_no_account() {
        use AgentInteractionProfileV1::NativeCli;
        let login = |account: &str, generation: Option<&str>| {
            AgentExecutionProfileV1::CredentialReference {
                reference_id: account.into(),
                credential_generation: generation.map(str::to_owned),
            }
        };
        let source = |execution_profile| AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: crate::ProviderIdV1::new("codex").unwrap(),
            interaction_profile: NativeCli,
            execution_profile,
            permission_mode: crate::ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        };
        let launch = AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: None,
        };
        let account = |source: &AgentRuntimeSelectionV1, target| {
            AgentRuntimeAtRestChoiceV1::between(source, NativeCli, &target, &launch).account
        };
        let unclaimed = source(login("work", None));
        assert_eq!(account(&unclaimed, login("work", Some("first"))), None);
        assert_eq!(
            account(&unclaimed, login("home", Some("first"))),
            Some(AgentRuntimeAtRestPickV1 {
                id: Some("home".into())
            })
        );
        assert_eq!(
            account(&unclaimed, AgentExecutionProfileV1::ProviderDefault),
            Some(AgentRuntimeAtRestPickV1 { id: None })
        );
        // A login signed in again since the Agent took it is a change.
        let claimed = source(login("work", Some("first")));
        assert_eq!(account(&claimed, login("work", Some("first"))), None);
        assert_eq!(
            account(&claimed, login("work", Some("second"))),
            Some(AgentRuntimeAtRestPickV1 {
                id: Some("work".into())
            })
        );
    }

    #[test]
    fn a_default_choice_is_told_from_no_choice() {
        let choice = AgentRuntimeAtRestChoiceV1 {
            effort: Some(AgentRuntimeAtRestPickV1 { id: None }),
            ..AgentRuntimeAtRestChoiceV1::default()
        };
        let json = serde_json::to_value(&choice).unwrap();
        assert_eq!(json, serde_json::json!({ "effort": { "id": null } }));
        assert_eq!(
            serde_json::from_value::<AgentRuntimeAtRestChoiceV1>(json).unwrap(),
            choice
        );
    }
}
