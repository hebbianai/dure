//! The own login a Chat's runtime could not be reattached on (#2662). After
//! a backend restart, recovery reattaches each Chat's exact runtime, and a
//! Resume asks for the same. When that runtime's own login can't be used
//! (signed out, gone, or no longer the one its binding names), nothing takes
//! the input that waits for it, while its conversation alone still reads as
//! working. Recovery and a refused Resume keep that failure here, for the
//! binding the store holds after the refusal, so every reader of the
//! conversation reads such input as waiting on that error
//! (`ConversationActivity::waiting_on_person`).
//!
//! A runtime whose refusal only a person's Resume clears is kept here the
//! same way, with the refusal's code: one recovery or a refused Resume
//! stopped trying (`Retry::Resume` in `agent_runtime_recovery`), or one it
//! still tries on a timer that can't clear it. Nothing takes its input until
//! then either, so the conversation's input waits on that person too.
//!
//! It is kept in memory only and never written to the store. A backend that
//! starts again knows it once its recovery's attach of that runtime, which
//! startup restore makes, fails the same way. A runtime that registers for
//! the conversation clears it, and so does a close that stopped it; a
//! binding that changed reads none, and its first reader drops it.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use dure_app::{
    AgentClientMessageIdV1, AgentIdV1, AgentInteractionBindingV1, AgentInteractionSessionIdV1,
};

/// The codes a runtime gives for its own login, which the clients word
/// (`cli/lib/contracts/agent-login-failures.mjs`): `AGENT_LOGIN_FAILURES`,
/// then Claude's codes for the first two (`RESUME_LOGIN_REFUSALS`).
const OWN_LOGIN_CODES: [&str; 6] = [
    "managed_provider_credential_unavailable",
    "managed_provider_credential_stale",
    "codex_app_server_credential_unavailable",
    "codex_app_server_credential_stale",
    "claude_conversation_credential_unavailable",
    "claude_conversation_credential_stale",
];

/// The failure each code names, as `resumeLoginFailure` reads it: Claude's
/// codes name the first two.
fn own_login_failure(code: &str) -> Option<&'static str> {
    match code {
        "claude_conversation_credential_unavailable" => Some(OWN_LOGIN_CODES[0]),
        "claude_conversation_credential_stale" => Some(OWN_LOGIN_CODES[1]),
        code => OWN_LOGIN_CODES[..4]
            .iter()
            .copied()
            .find(|known| *known == code),
    }
}

/// Why the session's own login can't be used, in the CLI's words for each
/// failure (`OWN_LOGIN_WORDS` in the same contract), for a runtime's code.
pub(crate) fn own_login_words(code: &str) -> Option<&'static str> {
    Some(match own_login_failure(code)? {
        "managed_provider_credential_unavailable" => {
            "The session's account can't be used on this backend: its folder is missing from the accounts in this backend's Dure home, or the account isn't registered here."
        }
        "managed_provider_credential_stale" => {
            "The session's account was registered again since the session started, so the session no longer runs on the login it names."
        }
        "codex_app_server_credential_unavailable" => {
            "The session's provider says nobody is signed in to its account."
        }
        _ => {
            "The session's provider runs on another account folder than the one the session names."
        }
    })
}

// The checks of an account's folder a launch prepares it by, which a
// refusal of that login names beside its code as `reasonCheck`, and the
// clients word (`PREPARATION_CHECK_WORDS` in the same contract): the
// domain's closed list, which a transition's journal also keeps (#2662).
use dure_app::AGENT_RUNTIME_LOGIN_CHECKS as PREPARATION_CHECKS;

/// Checks a start's message names only by their code, which its detail
/// still names, with the endings of the messages that are read as them (any,
/// when none is listed): the sign-in file a launch checks in the account's
/// folder, or that folder or one Dure keeps it in, isn't a private file or
/// folder of the backend's user, a link for example. They are the checks a
/// person most often meets (#2662). A folder Dure couldn't inspect, or one
/// that changed while it was prepared, names the folder's code too, and its
/// words would say the wrong cause.
const CODE_ONLY_CHECKS: [(&str, &[&str]); 2] = [
    ("credential_file_untrusted: ", &[]),
    (
        "credential_directory_untrusted: ",
        &[
            " must be a real directory",
            " must be owned by the current user",
            " must be a real directory that only the current user can open",
        ],
    ),
];

/// The check a launch preparation's refusal names in its `detail`, as
/// `ProviderCredentialLaunchFailureV1` keeps it ("code: sentence", the
/// account in front of it or not), when it is one a person can do something
/// about, as a start names it or as only its code names it, and one of
/// [`PREPARATION_CHECKS`]. A folder that couldn't be inspected is one; any
/// other operation that failed on it is not, as its words would say the
/// wrong cause.
pub(crate) fn preparation_check(detail: Option<&str>) -> Option<&'static str> {
    let detail = detail?;
    let check = crate::provider_credential_profile::public_check_in(detail).or_else(|| {
        // The code starts the detail or follows a space, so a longer
        // code that ends in it is not read as it.
        CODE_ONLY_CHECKS.iter().find_map(|(check, endings)| {
            detail
                .match_indices(check)
                .find(|(at, _)| *at == 0 || detail.as_bytes()[at - 1] == b' ')
                .map(|(at, _)| &detail[at..])
                .filter(|found| {
                    endings.is_empty() || endings.iter().any(|ending| found.ends_with(ending))
                })
        })
    })?;
    let code = check.split(':').next()?;
    PREPARATION_CHECKS
        .iter()
        .copied()
        .find(|known| *known == code)
}

/// Whether a launch preparation refusal reports conflicting own entries in an
/// account folder where Dure links shared provider state
/// (`credential_overlay_wrong_type` or `credential_overlay_wrong_target`).
pub(crate) fn is_own_entries_check(detail: Option<&str>) -> bool {
    matches!(
        preparation_check(detail),
        Some("credential_overlay_wrong_type" | "credential_overlay_wrong_target")
    )
}

/// Why an account can't be used when preparing its folder failed `check`,
/// and what fixes it, in the CLI's words for that check
/// (`PREPARATION_CHECK_WORDS`): the end of a sentence that says whose
/// account can't be used on this backend. They name what to fix, never
/// where.
pub(crate) fn preparation_check_words(check: &str) -> Option<&'static str> {
    Some(match check {
        "credential_overlay_wrong_type" | "credential_overlay_wrong_target" => {
            "its folder has its own files, folders or links where Dure shares the provider's, so leave active files intact and use another account or sign in separately."
        }
        "credential_overlay_io" => {
            "Dure couldn't inspect its shared folders, so check that the backend's user can read and enter the provider's folder and the account's."
        }
        "credential_overlay_source_untrusted" => {
            "Dure couldn't verify the provider's shared files, so check that the backend's user owns them and that each shared folder in the provider's home is a real folder."
        }
        "credential_overlay_home_unreadable" => {
            "the provider's own settings file, which its settings come from, has a mistake in it, so correct that file."
        }
        "credential_overlay_unwritable" => {
            "Dure couldn't write its settings files, so free some disk space or let the backend's user write in the account's folder."
        }
        "provider_account_login_exposed" => {
            "other users of this computer can read its sign-in, so sign the account in again."
        }
        "provider_account_login_untrusted" => {
            "its sign-in is not a private file of this user, a link for example, so remove the account and add it again."
        }
        "provider_account_login_unreadable" => {
            "Dure couldn't check that its sign-in is private, so check that the backend's user can read the account's folder."
        }
        "credential_file_untrusted" => {
            "its sign-in file is a link or another file that isn't private to this user, so add the account again under a different name and sign in."
        }
        "credential_directory_untrusted" => {
            "its folder, or Dure's accounts folder, is a link or isn't private to the backend's user, so make it a real folder that only that user can open."
        }
        _ => return None,
    })
}

/// Why the session's own login failed with `code`, the check its folder
/// failed, `check`, named instead when there is one: only a login that
/// can't be used names one, as `ownLoginWords` says it.
pub(crate) fn login_words(code: &str, check: Option<&str>) -> Option<String> {
    match (
        own_login_failure(code),
        check.and_then(preparation_check_words),
    ) {
        (Some("managed_provider_credential_unavailable"), Some(words)) => Some(format!(
            "The session's account can't be used on this backend: {words}"
        )),
        _ => own_login_words(code).map(str::to_owned),
    }
}

/// Whether switching the Agent to its own account again clears this
/// failure, as `clearsBySwitchingAgain` says: only a login registered again
/// since the session started does.
pub(crate) fn clears_by_switching_again(code: &str) -> bool {
    own_login_failure(code) == Some(OWN_LOGIN_CODES[1])
}

/// Whether the login can come back by itself, once its account can be used
/// again: an unavailable one. A login registered again stays old, and a
/// provider on another account folder stays there.
pub(crate) fn comes_back_by_itself(code: &str) -> bool {
    matches!(
        own_login_failure(code),
        Some("managed_provider_credential_unavailable" | "codex_app_server_credential_unavailable")
    )
}

/// What a person must do before a conversation's runtime takes its input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WaitsFor {
    /// Sign the runtime's own login in again, or switch to it again.
    Login,
    /// Resume it, which tries it again: a failed relaunch, a `StopFailed`, a
    /// `SourceBusy` or an `ExplicitRecoveryRequired` that a Resume starts by
    /// itself, as Claude's recorded host attach that failed (#3870).
    /// Recovery stopped trying it, or tries it on a timer that may not clear
    /// it. The start hold, which ends by itself, is none of these.
    Resume,
    /// A person's fix, and then a Resume (#3475). Until the fix a Resume
    /// only repeats the refusal, as while its folder is gone, its host has no
    /// room or its provider's program is missing, and doesn't count toward
    /// the start hold. Most of these wait for that Resume; recovery tries the
    /// rest on a timer too.
    Person,
}

impl WaitsFor {
    /// Its name: in the attention id, and in the activity feed's `wait`.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Resume => "resume",
            Self::Person => "person",
        }
    }
}

/// Why a conversation's exact runtime could not be reattached.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReattachFailure {
    /// The runtime's code for it. For a login, one of the closed set a
    /// Resume refused for the same login names as its `reasonCode`
    /// (`cli/lib/contracts/agent-login-failures.mjs`). A park's code is
    /// never one ([`wire_reason_code`]): a park is kept for a refusal that
    /// isn't a login's, or for a failed relaunch, which is a failed launch.
    pub(crate) reason_code: String,
    /// The check of the account's folder that failed, when preparing it
    /// refused the login: one of [`PREPARATION_CHECKS`].
    pub(crate) check: Option<&'static str>,
    pub(crate) waits_for: WaitsFor,
}

impl ReattachFailure {
    /// The wait of the input queued first, `first`, on this failure.
    pub(crate) fn waiting(self, first: &AgentClientMessageIdV1) -> PersonWait {
        PersonWait {
            attention_id: format!(
                "{}:{}:{}",
                self.waits_for.as_str(),
                self.reason_code,
                first.as_str()
            ),
            reason_code: self.reason_code,
            check: self.check,
            waits_for: self.waits_for,
        }
    }
}

/// Input that waits on a person: on a login its runtime could not be
/// reattached on, or on a runtime only a person can start again after its
/// refusal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PersonWait {
    /// The runtime's code for the login or the refusal.
    pub(crate) reason_code: String,
    /// The check of the account's folder that failed, if one did.
    pub(crate) check: Option<&'static str>,
    pub(crate) waits_for: WaitsFor,
    /// What the error attention waits on, as a failed turn's row names a
    /// turn's: the runtime's code and the input queued first, which the store
    /// keeps. Retries that fail the same way are one wait, whatever runtime
    /// each writes (Codex writes a new binding for each relaunch it tries),
    /// also after a restart. A login that fails another way, as after a
    /// switch to the account again, says something new: a new wait. So is
    /// one that fails again after that input ran, with other input first.
    /// The app and the phone tell a person of each once by it, and a parent
    /// hears of each once.
    pub(crate) attention_id: String,
}

struct Kept {
    binding: AgentInteractionBindingV1,
    reason_code: String,
    check: Option<&'static str>,
    waits_for: WaitsFor,
}

#[derive(Default)]
struct Failures {
    /// One failure a conversation at most: the newest for its binding.
    kept: BTreeMap<AgentInteractionSessionIdV1, Kept>,
    /// The Agents whose failure a registration cleared, until their readers
    /// are told.
    cleared: BTreeSet<AgentIdV1>,
}

#[derive(Default)]
pub(crate) struct ReattachFailures(Mutex<Failures>);

impl ReattachFailures {
    /// Keeps that `binding`'s own login failed, or that only a person can
    /// start it again, with the runtime's code, as `waits_for` says, unless
    /// `taken` says a runtime has taken the conversation meanwhile;
    /// it is asked under this record's lock, which a registration's
    /// [`Self::registered`] takes after it registered. True when readers read
    /// something new.
    pub(crate) fn keep(
        &self,
        binding: &AgentInteractionBindingV1,
        reason_code: &str,
        check: Option<&'static str>,
        waits_for: WaitsFor,
        taken: impl FnOnce() -> bool,
    ) -> bool {
        let Ok(mut failures) = self.0.lock() else {
            return false;
        };
        let known = failures
            .kept
            .get(&binding.interaction_session_id)
            .is_some_and(|kept| {
                kept.binding.same_runtime_authority(binding)
                    && kept.reason_code == reason_code
                    && kept.check == check
                    && kept.waits_for == waits_for
            });
        if known || taken() {
            return false;
        }
        failures.kept.insert(
            binding.interaction_session_id.clone(),
            Kept {
                binding: binding.clone(),
                reason_code: reason_code.to_owned(),
                check,
                waits_for,
            },
        );
        true
    }

    /// The failure kept for `binding`'s conversation, while `binding` is the
    /// one that failed: a binding that changed since is another runtime. A
    /// binding newer than the one that failed drops it, as nothing waits on
    /// that login any more; an older one, read before the change, leaves it.
    pub(crate) fn of(&self, binding: &AgentInteractionBindingV1) -> Option<ReattachFailure> {
        let mut failures = self.0.lock().ok()?;
        let kept = failures.kept.get(&binding.interaction_session_id)?;
        if kept.binding.same_runtime_authority(binding) {
            return Some(ReattachFailure {
                reason_code: kept.reason_code.clone(),
                check: kept.check,
                waits_for: kept.waits_for,
            });
        }
        if kept.binding.binding_revision < binding.binding_revision {
            failures.kept.remove(&binding.interaction_session_id);
        }
        None
    }

    /// A runtime registered for the conversation: it takes its input now.
    /// Its readers are told once [`Self::take_cleared`] is.
    pub(crate) fn registered(&self, interaction_session_id: &AgentInteractionSessionIdV1) {
        if let Ok(mut failures) = self.0.lock()
            && let Some(kept) = failures.kept.remove(interaction_session_id)
        {
            failures.cleared.insert(kept.binding.agent_id);
        }
    }

    /// The conversation was stopped: nothing of it waits any more.
    pub(crate) fn forget(&self, interaction_session_id: &AgentInteractionSessionIdV1) {
        if let Ok(mut failures) = self.0.lock() {
            failures.kept.remove(interaction_session_id);
        }
    }

    /// The Agents whose failure a registration cleared since the last call.
    pub(crate) fn take_cleared(&self) -> Vec<AgentIdV1> {
        self.0
            .lock()
            .map(|mut failures| std::mem::take(&mut failures.cleared).into_iter().collect())
            .unwrap_or_default()
    }
}

/// Whether a runtime's code may go on the wire as a `reasonCode`: only the
/// codes the clients word for a session's own login.
pub(crate) fn wire_reason_code(code: &str) -> bool {
    OWN_LOGIN_CODES.contains(&code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{
        AgentExecutionProfileV1, AgentProviderRuntimeFenceV1, AgentTimelineEpochV1, ProviderIdV1,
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

    fn failure(code: &str) -> Option<ReattachFailure> {
        Some(ReattachFailure {
            reason_code: code.into(),
            check: None,
            waits_for: WaitsFor::Login,
        })
    }

    #[test]
    fn a_failure_is_kept_for_its_exact_binding_until_a_runtime_registers() {
        let failures = ReattachFailures::default();
        let failed = binding("runtime-1");
        assert_eq!(failures.of(&failed), None);

        assert!(failures.keep(
            &failed,
            "managed_provider_credential_stale",
            None,
            WaitsFor::Login,
            || false
        ));
        assert_eq!(
            failures.of(&failed),
            failure("managed_provider_credential_stale")
        );
        // The same failure again tells readers nothing new; another code does.
        assert!(!failures.keep(
            &failed,
            "managed_provider_credential_stale",
            None,
            WaitsFor::Login,
            || false
        ));
        assert!(failures.keep(
            &failed,
            "managed_provider_credential_unavailable",
            None,
            WaitsFor::Login,
            || false
        ));

        // A later revision of the same runtime is the same binding.
        let mut revised = failed.clone();
        revised.binding_revision = 2;
        revised.updated_at_ms = 5;
        assert_eq!(
            failures.of(&revised),
            failure("managed_provider_credential_unavailable")
        );

        // A binding that changed is another runtime.
        assert_eq!(failures.of(&binding("runtime-2")), None);

        // A registration clears it, and says whose it was once.
        failures.registered(&failed.interaction_session_id);
        assert_eq!(failures.of(&failed), None);
        assert_eq!(
            failures.take_cleared(),
            std::slice::from_ref(&failed.agent_id)
        );
        assert!(failures.take_cleared().is_empty());
        failures.registered(&failed.interaction_session_id);
        assert!(failures.take_cleared().is_empty());

        // A stop clears it without a word.
        assert!(failures.keep(
            &failed,
            "managed_provider_credential_stale",
            None,
            WaitsFor::Login,
            || false
        ));
        failures.forget(&failed.interaction_session_id);
        assert_eq!(failures.of(&failed), None);
        assert!(failures.take_cleared().is_empty());
    }

    /// A reader of a newer binding drops the failure of the older one; one
    /// that read the conversation before it changed leaves the newer one's.
    #[test]
    fn a_newer_binding_drops_the_failure_of_the_one_it_replaced() {
        let failures = ReattachFailures::default();
        let failed = binding("runtime-1");
        let mut newer = binding("runtime-2");
        newer.binding_revision = 2;
        assert!(failures.keep(
            &newer,
            "managed_provider_credential_stale",
            None,
            WaitsFor::Login,
            || false
        ));
        assert_eq!(failures.of(&failed), None);
        assert!(failures.of(&newer).is_some());

        let failures = ReattachFailures::default();
        assert!(failures.keep(
            &failed,
            "managed_provider_credential_stale",
            None,
            WaitsFor::Login,
            || false
        ));
        assert_eq!(failures.of(&newer), None);
        assert_eq!(failures.of(&failed), None, "the newer binding dropped it");
    }

    /// One name for the code and the input queued first, whichever runtime
    /// the failure was kept for: a retry that writes a new binding and fails
    /// the same way is the same wait.
    #[test]
    fn each_wait_is_named_by_its_code_and_first_queued_input() {
        let first = AgentClientMessageIdV1::new("message-1").unwrap();
        let wait = failure("managed_provider_credential_stale")
            .unwrap()
            .waiting(&first);
        assert_eq!(
            wait,
            PersonWait {
                reason_code: "managed_provider_credential_stale".into(),
                check: None,
                waits_for: WaitsFor::Login,
                attention_id: "login:managed_provider_credential_stale:message-1".into(),
            }
        );
        // A park is another wait than a login's, whatever the code, and a
        // wait on a person is another again.
        let parked = ReattachFailure {
            reason_code: "managed_provider_stop_failed".into(),
            check: None,
            waits_for: WaitsFor::Resume,
        }
        .waiting(&first);
        assert_eq!(
            parked.attention_id,
            "resume:managed_provider_stop_failed:message-1"
        );
        let explicit = ReattachFailure {
            reason_code: "managed_provider_request_invalid".into(),
            check: None,
            waits_for: WaitsFor::Person,
        }
        .waiting(&first);
        assert_eq!(
            explicit.attention_id,
            "person:managed_provider_request_invalid:message-1"
        );
    }

    /// A park is kept and cleared as a login is, and the same runtime
    /// parked after its login failed, or the other way, tells readers
    /// something new: one wait a conversation at most, the newest.
    #[test]
    fn a_park_replaces_a_login_failure_and_is_cleared_the_same_way() {
        let failures = ReattachFailures::default();
        let failed = binding("runtime-1");
        let code = "managed_provider_recovery_required";
        assert!(failures.keep(&failed, code, None, WaitsFor::Login, || false));
        assert!(failures.keep(&failed, code, None, WaitsFor::Resume, || false));
        assert!(!failures.keep(&failed, code, None, WaitsFor::Resume, || false));
        assert_eq!(
            failures.of(&failed).map(|kept| kept.waits_for),
            Some(WaitsFor::Resume)
        );

        failures.registered(&failed.interaction_session_id);
        assert_eq!(failures.of(&failed), None);
        assert_eq!(
            failures.take_cleared(),
            std::slice::from_ref(&failed.agent_id)
        );

        assert!(failures.keep(&failed, code, None, WaitsFor::Resume, || false));
        failures.forget(&failed.interaction_session_id);
        assert_eq!(failures.of(&failed), None);
        assert!(!failures.keep(&failed, code, None, WaitsFor::Resume, || true));
        assert_eq!(failures.of(&failed), None);
    }

    /// A login refused by a check of its account's folder keeps that check,
    /// and the same login with another check, or none, tells readers
    /// something new.
    #[test]
    fn a_failed_check_of_the_folder_is_kept_with_the_login() {
        let failures = ReattachFailures::default();
        let failed = binding("runtime-1");
        let unavailable = "managed_provider_credential_unavailable";
        let linked = Some("provider_account_login_untrusted");
        assert!(failures.keep(&failed, unavailable, linked, WaitsFor::Login, || false));
        assert!(!failures.keep(&failed, unavailable, linked, WaitsFor::Login, || false));
        assert_eq!(
            failures.of(&failed).unwrap().check,
            Some("provider_account_login_untrusted")
        );
        assert!(failures.keep(&failed, unavailable, None, WaitsFor::Login, || false));
        assert_eq!(failures.of(&failed).unwrap().check, None);
    }

    /// A refusal names a check only from the closed list, read from the
    /// detail as a launch preparation reports it, with the account in front
    /// of it or not; nothing else of the detail is kept.
    #[test]
    fn only_a_listed_check_is_read_from_the_detail() {
        for (detail, check) in [
            (
                Some(
                    "codex account acc-1 could not be prepared for launch: provider_account_login_untrusted: This account's sign-in is not a private file of this user",
                ),
                Some("provider_account_login_untrusted"),
            ),
            (
                Some("credential_overlay_io: inspect shared folder: Permission denied"),
                Some("credential_overlay_io"),
            ),
            // The sign-in file of a provider that keeps it in the folder.
            (
                Some(
                    "codex account acc-1 could not be prepared for launch: credential_file_untrusted: Codex credential must be a real file owned by the current user",
                ),
                Some("credential_file_untrusted"),
            ),
            (Some("credential_file_untrusted_v2: later"), None),
            (
                Some("remote_credential_file_untrusted: Codex credential must be a real file"),
                None,
            ),
            // The account's folder, or one Dure keeps it in, is a link.
            (
                Some(
                    "claude account acc-2 could not be prepared for launch: credential_directory_untrusted: profile directory must be a real directory",
                ),
                Some("credential_directory_untrusted"),
            ),
            (
                Some(
                    "credential_directory_untrusted: account root must be owned by the current user",
                ),
                Some("credential_directory_untrusted"),
            ),
            (
                Some(crate::provider_credential_profile::PRIVATE_FOLDER_REFUSAL),
                Some("credential_directory_untrusted"),
            ),
            // The folder's code for what isn't a link or someone else's
            // folder: a race, a folder that couldn't be inspected, a home
            // that couldn't be found.
            (
                Some(
                    "codex account acc-1 could not be prepared for launch: credential_directory_untrusted: profile changed while it was prepared",
                ),
                None,
            ),
            (
                Some(
                    "credential_directory_untrusted: profile directory: Permission denied (os error 13)",
                ),
                None,
            ),
            (
                Some(
                    "credential_directory_untrusted: inspect profile directory: Input/output error (os error 5)",
                ),
                None,
            ),
            (
                Some("credential_directory_untrusted: provider home is unavailable"),
                None,
            ),
            (
                Some(
                    "remote_credential_directory_untrusted: profile directory must be a real directory",
                ),
                None,
            ),
            (
                Some(
                    "claude account acc-2 could not be prepared for launch: credential_overlay_unwritable: write the new file: No space left on device",
                ),
                Some("credential_overlay_unwritable"),
            ),
            // Only a folder that couldn't be inspected names that check.
            (
                Some(
                    "codex account acc-1 could not be prepared for launch: credential_overlay_io: create shared link: No space left on device",
                ),
                None,
            ),
            (
                Some(
                    "codex account acc-1 could not be prepared for launch: provider_account_login_v9: later",
                ),
                None,
            ),
            (
                Some(
                    "codex account acc-1 could not be prepared for launch: provider_profile_prepare_failed",
                ),
                None,
            ),
            (Some("credential_overlay_io_v2: later"), None),
            (None, None),
        ] {
            assert_eq!(preparation_check(detail), check, "{detail:?}");
        }
        assert_eq!(
            PREPARATION_CHECKS.len(),
            map("PREPARATION_CHECK_WORDS").len()
        );
    }

    /// The words for each check are the clients' own, and only a login that
    /// can't be used is worded by its check.
    #[test]
    fn each_check_is_worded_as_the_clients_word_it() {
        let expected: Vec<(String, String)> = PREPARATION_CHECKS
            .iter()
            .map(|check| {
                (
                    (*check).to_owned(),
                    preparation_check_words(check).unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(map("PREPARATION_CHECK_WORDS"), expected);
        for words in PREPARATION_CHECKS
            .iter()
            .map(|check| preparation_check_words(check))
        {
            let words = words.unwrap();
            assert!(!words.contains('/') && !words.contains('~'), "{words}");
        }
        let linked = Some("provider_account_login_untrusted");
        for code in [
            "managed_provider_credential_unavailable",
            "claude_conversation_credential_unavailable",
        ] {
            assert_eq!(
                login_words(code, linked).as_deref(),
                Some(
                    "The session's account can't be used on this backend: its sign-in is not a private file of this user, a link for example, so remove the account and add it again."
                )
            );
        }
        for code in [
            "managed_provider_credential_stale",
            "codex_app_server_credential_unavailable",
        ] {
            assert_eq!(login_words(code, linked).as_deref(), own_login_words(code));
        }
        assert_eq!(
            login_words(
                "managed_provider_credential_unavailable",
                Some("credential_overlay_v9")
            )
            .as_deref(),
            own_login_words("managed_provider_credential_unavailable")
        );
        assert_eq!(login_words("provider_login_v9", linked), None);
    }

    #[test]
    fn a_runtime_that_took_the_conversation_meanwhile_keeps_none() {
        let failures = ReattachFailures::default();
        let failed = binding("runtime-1");
        assert!(!failures.keep(
            &failed,
            "managed_provider_credential_stale",
            None,
            WaitsFor::Login,
            || true
        ));
        assert_eq!(failures.of(&failed), None);
    }

    const CONTRACT: &str = include_str!("../../../../cli/lib/contracts/agent-login-failures.mjs");

    /// The part of the clients' contract between `start` and `end`.
    fn part(start: &str, end: &str) -> &'static str {
        CONTRACT
            .split_once(start)
            .and_then(|(_, rest)| rest.split_once(end))
            .unwrap_or_else(|| panic!("{start} in the clients' contract"))
            .0
    }

    /// The strings of the list `name` in the clients' contract.
    fn list(name: &str) -> Vec<String> {
        part(&format!("{name} = Object.freeze(["), "]);")
            .split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    }

    /// The entries of the map `name` in the clients' contract, one a line:
    /// `key: "text",`.
    fn map(name: &str) -> Vec<(String, String)> {
        part(&format!("{name} = Object.freeze({{"), "});")
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once(':')?;
                let text = value.trim().trim_end_matches(',');
                let text = text.strip_prefix('"')?.strip_suffix('"')?;
                Some((key.trim().to_owned(), text.to_owned()))
            })
            .collect()
    }

    /// Only a code the clients word goes on the wire: the clients' list,
    /// then Claude's codes for its first two, as the contract maps them.
    #[test]
    fn only_a_code_the_clients_word_goes_on_the_wire() {
        let mut codes = list("AGENT_LOGIN_FAILURES");
        let claude = map("RESUME_LOGIN_REFUSALS");
        for (code, failure) in &claude {
            assert_eq!(own_login_failure(code), Some(failure.as_str()), "{code}");
        }
        codes.extend(claude.into_iter().map(|(code, _)| code));
        assert_eq!(codes, OWN_LOGIN_CODES);
        for code in OWN_LOGIN_CODES {
            assert!(wire_reason_code(code), "{code}");
        }
        for code in [
            "",
            "Signed out",
            "relaunching_runtime_credential_unavailable",
        ] {
            assert!(!wire_reason_code(code), "{code:?}");
        }
    }

    /// The words for each failure are the clients' own, so a parent reads
    /// what a person does.
    #[test]
    fn each_failure_is_worded_as_the_clients_word_it() {
        let expected: Vec<(String, String)> = OWN_LOGIN_CODES[..4]
            .iter()
            .map(|code| {
                (
                    (*code).to_owned(),
                    own_login_words(code).unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(map("OWN_LOGIN_WORDS"), expected);
        assert_eq!(
            own_login_words("claude_conversation_credential_stale"),
            own_login_words("managed_provider_credential_stale")
        );
        assert_eq!(
            own_login_words("relaunching_runtime_credential_unavailable"),
            None
        );
        assert!(clears_by_switching_again(
            "claude_conversation_credential_stale"
        ));
        assert!(!clears_by_switching_again(
            "codex_app_server_credential_stale"
        ));
        assert!(comes_back_by_itself(
            "claude_conversation_credential_unavailable"
        ));
        assert!(!comes_back_by_itself("codex_app_server_credential_stale"));
    }
}
