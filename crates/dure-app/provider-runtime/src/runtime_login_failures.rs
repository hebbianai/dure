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
    AGENT_RUNTIME_LOGIN_CHECKS, AgentClientMessageIdV1, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1,
};
use dure_provider_profile::CHANGEABLE_BY_OTHERS;

/// The codes a runtime gives for its own login, which the clients word
/// (`cli/lib/contracts/agent-login-failures.mjs`): `AGENT_LOGIN_FAILURES`,
/// then Claude's codes for the first two (`RESUME_LOGIN_REFUSALS`).
pub(crate) const FORGOTTEN_CREDENTIAL_PROFILE: &str = "provider_credential_profile_forgotten";

pub(crate) const PRIVATE_FOLDER_REFUSAL: &str = "credential_directory_untrusted: account folder must \
     be a real directory that only the current user can open";

pub(crate) fn public_check_in(detail: &str) -> Option<&str> {
    const CHECKS: &[&str] = &[
        "credential_multiple_accounts_unsupported: ",
        "credential_changeable_by_others: ",
        "credential_overlay_wrong_type: ",
        "credential_overlay_wrong_target: ",
        "credential_overlay_source_untrusted: ",
        "credential_overlay_io: inspect ",
        "provider_account_login_",
        "credential_overlay_unwritable: ",
        "credential_overlay_home_unreadable: ",
        FORGOTTEN_CREDENTIAL_PROFILE,
    ];
    CHECKS
        .iter()
        .find_map(|check| detail.find(check).map(|at| &detail[at..]))
}

#[cfg_attr(not(test), cfg(feature = "test-support"))]
pub const WINDOWS_ACCOUNT_REFUSAL: &str = "credential_multiple_accounts_unsupported: Only Codex and Claude can have several accounts on Windows yet.";

#[test]
fn windows_account_refusal_is_public_without_becoming_a_journal_check() {
    let detail =
        format!("claude account work could not be prepared for launch: {WINDOWS_ACCOUNT_REFUSAL}");
    assert_eq!(public_check_in(&detail), Some(WINDOWS_ACCOUNT_REFUSAL));
    assert_eq!(preparation_check(Some(&detail)), None);
}

/// A start's sentence says what it is and what to do.
#[test]
fn what_others_may_change_is_named_to_the_person() {
    for what in [
        "codex-work in accounts",
        "auth.json in codex-work",
        "config.toml in codex-work",
        "Dure's own folder .dure",
        "your user folder's .codex",
    ] {
        let refusal = format!(
            "{CHANGEABLE_BY_OTHERS}: Other accounts on this computer may change {what}. Take \
             their access away under its Properties, Security. Check the settings there for \
             anything you didn't add, then try again."
        );
        let detail = format!("codex account work could not be prepared for launch: {refusal}");
        assert_eq!(public_check_in(&detail), Some(refusal.as_str()));
        assert_eq!(preparation_check(Some(&detail)), Some(CHANGEABLE_BY_OTHERS));
    }
}

/// A journal's record with a check that its reader doesn't list is not read.
#[test]
fn a_journal_keeps_only_the_domain_s_checks() {
    for check in PREPARATION_CHECKS {
        assert!(AGENT_RUNTIME_LOGIN_CHECKS.contains(&journal_check(check)));
    }
}

pub(crate) const OWN_LOGIN_CODES: [&str; 6] = [
    "managed_provider_credential_unavailable",
    "managed_provider_credential_stale",
    "codex_app_server_credential_unavailable",
    "codex_app_server_credential_stale",
    "claude_conversation_credential_unavailable",
    "claude_conversation_credential_stale",
];

/// The failure each code names, as `resumeLoginFailure` reads it: Claude's
/// codes name the first two.
pub(crate) fn own_login_failure(code: &str) -> Option<&'static str> {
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

const JOURNAL_CHECKS: usize = AGENT_RUNTIME_LOGIN_CHECKS.len();

/// The checks of an account's folder a launch prepares it by, which a
/// refusal of that login names beside its code as `reasonCheck`, and the
/// clients word (`PREPARATION_CHECK_WORDS` in the same contract): the
/// domain's closed list, which a transition's journal also keeps (#2662),
/// and the one a journal keeps as another ([`journal_check`]).
pub(crate) const PREPARATION_CHECKS: [&str; JOURNAL_CHECKS + 1] = {
    let mut checks = [CHANGEABLE_BY_OTHERS; JOURNAL_CHECKS + 1];
    let mut at = 0;
    while at < JOURNAL_CHECKS {
        checks[at] = AGENT_RUNTIME_LOGIN_CHECKS[at];
        at += 1;
    }
    checks
};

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
pub fn preparation_check(detail: Option<&str>) -> Option<&'static str> {
    let detail = detail?;
    let check = public_check_in(detail).or_else(|| {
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

/// The check a transition's journal keeps for `check`: it takes only the
/// domain's, and the closest of them for the one that isn't is that the
/// account's folder isn't private.
pub fn journal_check(check: &str) -> &str {
    if check == CHANGEABLE_BY_OTHERS {
        "credential_directory_untrusted"
    } else {
        check
    }
}

/// Whether a launch preparation refusal reports conflicting own entries in an
/// account folder where Dure links shared provider state
/// (`credential_overlay_wrong_type` or `credential_overlay_wrong_target`).
pub fn is_own_entries_check(detail: Option<&str>) -> bool {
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
pub fn preparation_check_words(check: &str) -> Option<&'static str> {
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
        CHANGEABLE_BY_OTHERS => {
            "other accounts of this computer may change its folder, its sign-in or settings, or Dure's or the provider's own folder, so take their access away under Properties, Security, and check the settings for anything you didn't add."
        }
        _ => return None,
    })
}

/// Why the session's own login failed with `code`, the check its folder
/// failed, `check`, named instead when there is one: only a login that
/// can't be used names one, as `ownLoginWords` says it.
pub fn login_words(code: &str, check: Option<&str>) -> Option<String> {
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
pub fn clears_by_switching_again(code: &str) -> bool {
    own_login_failure(code) == Some(OWN_LOGIN_CODES[1])
}

/// Whether the login can come back by itself, once its account can be used
/// again: an unavailable one. A login registered again stays old, and a
/// provider on another account folder stays there.
pub fn comes_back_by_itself(code: &str) -> bool {
    matches!(
        own_login_failure(code),
        Some("managed_provider_credential_unavailable" | "codex_app_server_credential_unavailable")
    )
}

/// What a person must do before a conversation's runtime takes its input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitsFor {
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
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Resume => "resume",
            Self::Person => "person",
        }
    }
}

/// Why a conversation's exact runtime could not be reattached.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReattachFailure {
    /// The runtime's code for it. For a login, one of the closed set a
    /// Resume refused for the same login names as its `reasonCode`
    /// (`cli/lib/contracts/agent-login-failures.mjs`). A park's code is
    /// never one ([`wire_reason_code`]): a park is kept for a refusal that
    /// isn't a login's, or for a failed relaunch, which is a failed launch.
    pub reason_code: String,
    /// The check of the account's folder that failed, when preparing it
    /// refused the login: one of [`PREPARATION_CHECKS`].
    pub check: Option<&'static str>,
    pub waits_for: WaitsFor,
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
pub struct PersonWait {
    /// The runtime's code for the login or the refusal.
    pub reason_code: String,
    /// The check of the account's folder that failed, if one did.
    pub check: Option<&'static str>,
    pub waits_for: WaitsFor,
    /// What the error attention waits on, as a failed turn's row names a
    /// turn's: the runtime's code and the input queued first, which the store
    /// keeps. Retries that fail the same way are one wait, whatever runtime
    /// each writes (Codex writes a new binding for each relaunch it tries),
    /// also after a restart. A login that fails another way, as after a
    /// switch to the account again, says something new: a new wait. So is
    /// one that fails again after that input ran, with other input first.
    /// The app and the phone tell a person of each once by it, and a parent
    /// hears of each once.
    pub attention_id: String,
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
pub fn wire_reason_code(code: &str) -> bool {
    OWN_LOGIN_CODES.contains(&code)
}
