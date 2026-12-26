//! Whether a Host's key is trusted, asked before anything logs in to it.
//!
//! `dure client host add` reports it with a new Host, and `dure profiles add`
//! has the app pin the keys it lists ([`profile_pin`]). Both ask the app, so
//! they get the answer every
//! connection to the Host gets: where OpenSSH sends it, and the keys OpenSSH
//! trusts for it there ([`Local::locate`]). Nothing logs in to the Host. A
//! Host behind a jump host is reached through it, which logs in to the jump
//! host as every connection does.
//!
//! What an answer says is written here: text a route's proxy printed travels
//! apart from it, as `detail`, and a changed key comes with no command, since
//! only whoever runs the server can say what to do about it.
//!
//! Two things here store a key, in Dure's own known_hosts
//! ([`super::accepted`]): a fingerprint given on the command line that the
//! server's key matches, for a first key only, and a person accepting the key
//! a card asked them about. What every answer printed or trusted is kept for
//! the first rule. A check for a registered Host whose key is unknown asks the
//! person on that card ([`super::accepted::asks`]).

#[cfg(not(windows))]
pub(crate) mod profile_pin;

use super::accepted::asks::{self, Ask, AskReceipt};
use super::accepted::{is_sha256_fingerprint, AcceptedLine, Locked, Said, Via};
use super::known_hosts;
use super::refusal::{rejected, HostRefusal};
use super::route::{saved_alias, saved_host, Local};
use hmux_ssh_transport::{
    host_key_algorithms, key_type_of, read_server_host_key, HostKey, JumpHostFailure, KnownHost,
    Located, ProxyRoute, RejectedKey, SavedHost, ShownKey, SshEndpoint, SshTransportError, Untrusted,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How long a server may take to show its key: through a route, that also
/// covers the proxy reaching the server.
const KEY_TIMEOUT: Duration = Duration::from_secs(20);

/// A Host as a question about its key sees it: where it is and how it is
/// reached, never how it logs in.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct KeyQuestion {
    host: String,
    port: u16,
    user: String,
    /// `auto`, `key` or `password`: whether the Host sends a password, which
    /// decides where it may follow its alias.
    auth: String,
    ssh_config_alias: Option<String>,
    known_hosts_name: Option<String>,
    #[serde(default)]
    route_digest: Option<String>,
    /// The registered Host's ID: a card asks the person about its key where
    /// the key is unknown, and a key accepted for it is written beside it.
    #[serde(default)]
    host_id: Option<String>,
}

impl KeyQuestion {
    fn endpoint(&self) -> SshEndpoint {
        SshEndpoint {
            host: self.host.clone(),
            port: self.port,
        }
    }

    fn saved<'a>(&'a self, endpoint: &'a SshEndpoint) -> SavedHost<'a> {
        saved_host(
            endpoint,
            &self.user,
            saved_alias(&self.known_hosts_name, &self.route_digest),
            Some(&self.auth),
        )
    }

    /// How the person knows the Host: its alias, or its address.
    fn name(&self) -> &str {
        self.ssh_config_alias.as_deref().unwrap_or(&self.host)
    }
}

/// A key OpenSSH accepts for the Host without asking.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrustedKey {
    /// Such as `ssh-ed25519`.
    key_type: String,
    /// The key itself, in base64, as known_hosts writes it.
    blob: String,
    /// `SHA256:` and the key's digest in unpadded base64.
    fingerprint: String,
}

impl From<HostKey> for TrustedKey {
    fn from(key: HostKey) -> Self {
        Self {
            key_type: key.key_type,
            blob: key.blob,
            fingerprint: key.fingerprint,
        }
    }
}

/// The keys trusted for a Host, or why there are none.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub(crate) enum TrustedKeys {
    Trusted { keys: Vec<TrustedKey> },
    /// `advice` is the sentence to pass on; `refusal` its parts, where no key
    /// is on file for the Host.
    Untrusted {
        advice: String,
        refusal: Option<HostRefusal>,
    },
}

/// Why a key on file stops the Host.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ChangeReason {
    /// Another key is on file for it.
    Changed,
    /// The key it showed, or every key on file, is marked as revoked.
    Revoked,
    /// Its alias now leads to another machine than it was saved with.
    Moved,
}

/// What the Host's server showed, and what that means.
#[derive(Debug, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum KeyCheck {
    /// It showed a key OpenSSH accepts for it.
    Known { fingerprint: String, key_type: String },
    /// Nothing on file says anything about the key it showed, or about a jump
    /// host on the way. A person checks and accepts it with `command` once.
    Unknown {
        fingerprint: Option<String>,
        key_type: Option<String>,
        command: Option<String>,
        advice: String,
        refusal: HostRefusal,
    },
    /// A key on file stops it. Only whoever runs the server can say what to
    /// do, so there is no command.
    Changed {
        fingerprint: String,
        key_type: String,
        reason: ChangeReason,
        advice: String,
    },
    /// Its key could not be read. `detail` is what the route printed, as it
    /// printed it. `unreached` is there only where the server gave no answer
    /// ([`unreached`]).
    Unchecked {
        advice: String,
        detail: Option<String>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        unreached: bool,
    },
}

impl KeyCheck {
    fn unchecked(advice: String, detail: Option<String>) -> Self {
        Self::Unchecked {
            advice,
            detail,
            unreached: false,
        }
    }

    /// What this answer says about the Host's name, to keep.
    fn said(&self) -> Option<Said<'_>> {
        match self {
            Self::Known { fingerprint, .. } => Some(Said::Trusted(std::slice::from_ref(fingerprint))),
            Self::Unknown {
                fingerprint: Some(fingerprint),
                ..
            } => Some(Said::Shown(fingerprint)),
            Self::Changed { fingerprint, .. } => Some(Said::Changed(fingerprint)),
            Self::Unknown { .. } | Self::Unchecked { .. } => None,
        }
    }
}

/// A key check, and the card it raised for a registered Host whose key is
/// unknown.
#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct AskedKeyCheck {
    #[serde(flatten)]
    check: KeyCheck,
    #[serde(skip_serializing_if = "Option::is_none")]
    ask: Option<AskReceipt>,
}

impl From<KeyCheck> for AskedKeyCheck {
    fn from(check: KeyCheck) -> Self {
        Self { check, ask: None }
    }
}

/// A key check for a fingerprint given on the command line, and what became
/// of that fingerprint.
#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct GivenKeyCheck {
    #[serde(flatten)]
    check: KeyCheck,
    given: Given,
    #[serde(skip_serializing_if = "Option::is_none")]
    ask: Option<AskReceipt>,
}

/// What became of a person's answer on the card that asked about a key.
#[derive(Debug, PartialEq, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum AskAnswer {
    /// Dure's connections trust the key from `at` on.
    Accepted { at: String },
    /// No card asks about that key again until the person asks again.
    Declined,
    /// The key is trusted already, so nothing was added.
    AlreadyTrusted,
    /// The card's ask is no longer there: it was answered, another key took
    /// its place, or the Host is looked up under another name now.
    Stale,
    /// Something on file says something about the key now.
    NotUnknown { advice: String },
    /// Dure could not keep the answer.
    Refused { advice: String },
    /// Only from a phone: it may not accept this ask, which the card asks
    /// twice about. The person answers it on the computer.
    CheckOnComputer,
}

/// Who answers a card, and what the answer must still match.
#[derive(Clone, Copy)]
pub(crate) enum Answerer<'a> {
    /// The main window's card.
    Card,
    /// The person's own paired phone. The ask must still be the one it
    /// showed: under `name`, since `since`, and accepted in one press. The
    /// phone must still be paired (`may_write`) when the answer is written. The
    /// Windows build has no phone hub.
    #[cfg_attr(windows, allow(dead_code))]
    Phone {
        name: &'a str,
        since: &'a str,
        may_write: &'a dyn Fn() -> bool,
    },
}

/// What became of a fingerprint given on the command line.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Given {
    fingerprint: String,
    outcome: GivenOutcome,
    /// The sentence to pass on, in Dure's words.
    advice: String,
    /// When the key was accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
}

/// Only `accepted` stores a key.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum GivenOutcome {
    /// The server's key matched, and Dure trusts it now.
    Accepted,
    /// The server's key matched one trusted already. Nothing was added.
    AlreadyTrusted,
    /// The server showed another key.
    Mismatch,
    /// Dure had seen the name, or printed that fingerprint, before it was
    /// given.
    ShownBefore,
    /// A key was trusted or reported changed for the name before.
    Replaced,
    /// The Host's key is not one nothing is on file for.
    NotUnknown,
    /// Dure could not keep it.
    Refused,
}

/// What a check saw: where the Host goes, and the key its server showed.
struct Seen {
    located: Located,
    key: HostKey,
    asked: Vec<&'static str>,
}

/// A check, and what it saw where it got that far.
struct Inspected {
    check: KeyCheck,
    seen: Option<Seen>,
}

impl Local {
    /// The keys OpenSSH accepts for the Host without asking, where every
    /// connection to it looks them up.
    pub(crate) fn trusted_keys(&self, question: &KeyQuestion) -> TrustedKeys {
        let endpoint = question.endpoint();
        let saved = question.saved(&endpoint);
        let located = match self.locate(saved, question.ssh_config_alias.as_deref()) {
            Ok(located) => located,
            Err(failure) => {
                return TrustedKeys::Untrusted {
                    advice: uncoded(failure),
                    refusal: None,
                }
            }
        };
        self.retire_superseded(&located.known_host);
        match located.trusted_keys() {
            Ok(keys) => {
                let fingerprints = keys.iter().map(|key| key.fingerprint.clone()).collect::<Vec<_>>();
                // Never printed without a record of them.
                if !self.remember(&located.known_host.entry, Said::Trusted(&fingerprints)) {
                    return TrustedKeys::Untrusted {
                        advice: format!(
                            "Dure could not keep a record of the keys trusted for {}, so none are \
                             given.",
                            located.known_host.entry
                        ),
                        refusal: None,
                    };
                }
                TrustedKeys::Trusted {
                    keys: keys.into_iter().map(TrustedKey::from).collect(),
                }
            }
            Err(why) => TrustedKeys::Untrusted {
                advice: format!("{}.", known_hosts::reason(&located.known_host, false, &why)),
                refusal: Some(known_hosts::untrusted(&located.known_host, false, &why)),
            },
        }
    }

    /// The key the Host's server shows now, read by a handshake that ends
    /// before anything logs in, and whether it is trusted.
    pub(crate) fn check_key(&self, question: &KeyQuestion) -> AskedKeyCheck {
        let Inspected { check, seen } = self.inspect(question);
        let Some(seen) = &seen else {
            return check.into();
        };
        match self.keep_and_ask(seen, &check, question.host_id.as_deref()) {
            Ok(ask) => AskedKeyCheck { check, ask },
            // Never printed without a record of it.
            Err(()) => KeyCheck::unchecked(
                format!(
                    "Dure could not keep a record of the key {} showed, so it is not shown.",
                    question.name()
                ),
                None,
            )
            .into(),
        }
    }

    /// Keeps what `check` said about the name `seen` read. For the registered
    /// Host `host_id`, an unknown key asks the person on a card, and a key
    /// that reads trusted or changed ends the name's ask. Answers the ask, or
    /// `Err` where what was said could not be kept, which is then never
    /// printed. A card that can't be raised leaves the check as it is.
    fn keep_and_ask(
        &self,
        seen: &Seen,
        check: &KeyCheck,
        host_id: Option<&str>,
    ) -> Result<Option<AskReceipt>, ()> {
        let name = seen.name();
        let Some(said) = check.said() else {
            return Ok(None);
        };
        let (Some(keys), Some(host_id)) = (&self.dure_keys, host_id) else {
            return if self.remember(name, said) { Ok(None) } else { Err(()) };
        };
        let kept = keys.lock().and_then(|locked| {
            let mut record = locked.record()?;
            locked.keep(&mut record, name, said)?;
            Ok(locked)
        });
        let locked = kept.map_err(|failure| {
            eprintln!("[ssh] Dure's SSH key record was not updated: {failure}");
        })?;
        Ok(ask_about(&locked, check, seen, host_id, None))
    }

    /// [`Self::check_key`], then the key the server showed is trusted from now
    /// on where it matches `given` and is a first key for its name: nothing is
    /// on file for it, nothing was trusted or reported changed for it before,
    /// and Dure has not printed `given` for it before it was given.
    pub(crate) fn check_given_key(&self, question: &KeyQuestion, given: &str) -> GivenKeyCheck {
        // Within the app's budget for the request, with room to answer.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
        let Inspected { check, seen } = self.inspect(question);
        let Some(seen) = seen else {
            return given_answer(check, given, GivenOutcome::NotUnknown, None, None);
        };
        let Some(keys) = &self.dure_keys else {
            return given_answer(check, given, GivenOutcome::Refused, None, Some(seen.name()));
        };
        // The server shows one key of its own choosing; the one given may be
        // another of its types.
        // Not where the answer is a refusal whatever the server shows.
        let refused_anyway = keys.lock().and_then(|locked| locked.record()).map_or(true, |record| {
            !record.started()
                || record.seen(seen.name())
                || record.printed(given)
                || record.of(seen.name()).replaces()
        });
        let (check, seen, also_read) = match &check {
            KeyCheck::Unknown { .. } if seen.key.fingerprint != given && !refused_anyway => {
                self.key_of_another_type(question, given, check, seen, deadline)
            }
            _ => (check, seen, Vec::new()),
        };
        let taken = keys
            .lock()
            .and_then(|locked| self.take_given(&locked, check, &seen, &also_read, question, given));
        match taken {
            Ok(answer) => answer,
            Err(failure) => {
                // Where Dure keeps its files is not for an agent to act on.
                eprintln!("[ssh] a key given for {} was not kept: {failure}", seen.name());
                let unchecked = KeyCheck::unchecked(
                    format!("Dure could not keep the key of {}.", question.name()),
                    None,
                );
                given_answer(unchecked, given, GivenOutcome::Refused, None, Some(seen.name()))
            }
        }
    }

    /// The rest of [`Self::check_given_key`], under the lock, and the card
    /// that asks the person about a key the fingerprint didn't stand for.
    fn take_given(
        &self,
        locked: &Locked<'_>,
        check: KeyCheck,
        seen: &Seen,
        also_read: &[String],
        question: &KeyQuestion,
        given: &str,
    ) -> Result<GivenKeyCheck, String> {
        let mut answer = self.given_outcome(locked, check, seen, also_read, question, given)?;
        if let Some(host_id) = question.host_id.as_deref() {
            let mismatch = (answer.given.outcome == GivenOutcome::Mismatch).then_some(given);
            answer.ask = ask_about(locked, &answer.check, seen, host_id, mismatch);
        }
        Ok(answer)
    }

    /// What became of `given`, under the lock: the record and both files are
    /// read again here, so nothing another writer did since the check is
    /// missed.
    fn given_outcome(
        &self,
        locked: &Locked<'_>,
        check: KeyCheck,
        seen: &Seen,
        also_read: &[String],
        question: &KeyQuestion,
        given: &str,
    ) -> Result<GivenKeyCheck, String> {
        let name = seen.name();
        let mut record = locked.record()?;
        if !record.started() {
            let mut answer = given_answer(check, given, GivenOutcome::Refused, None, Some(name));
            answer.given.advice = "Dure has not yet read the SSH hosts it knew before this \
                version, so nothing was trusted. Try again in a moment, or after restarting the \
                app if this stays."
                .to_string();
            return Ok(answer);
        }
        let before = record.of(name);
        // Never checked, connected to, refused or printed on this install, and
        // the fingerprint never printed for any name.
        let new_to_dure = !record.seen(name) && !record.printed(given);
        let shown = &seen.key.fingerprint;
        if let Some(said) = check.said() {
            locked.keep(&mut record, name, said)?;
        }
        for read in also_read {
            locked.keep(&mut record, name, Said::Shown(read))?;
        }
        // The record's reasons come first: they hold whatever key is shown.
        let outcome = match &check {
            KeyCheck::Known { fingerprint, .. } if fingerprint == given => GivenOutcome::AlreadyTrusted,
            KeyCheck::Known { .. } => GivenOutcome::Mismatch,
            KeyCheck::Unknown { .. } if before.replaces() => GivenOutcome::Replaced,
            KeyCheck::Unknown { .. } if !new_to_dure => GivenOutcome::ShownBefore,
            KeyCheck::Unknown { .. } if shown != given => GivenOutcome::Mismatch,
            KeyCheck::Unknown { .. } => GivenOutcome::Accepted,
            _ => GivenOutcome::NotUnknown,
        };
        if outcome != GivenOutcome::Accepted {
            return Ok(given_answer(check, given, outcome, None, Some(name)));
        }
        // As the check would read it now, with the files as they are.
        let now = recheck(seen);
        if !matches!(now, KeyCheck::Unknown { .. }) {
            if let Some(said) = now.said() {
                locked.keep(&mut record, name, said)?;
            }
            let outcome = match &now {
                KeyCheck::Known { .. } => GivenOutcome::AlreadyTrusted,
                _ => GivenOutcome::NotUnknown,
            };
            return Ok(given_answer(now, given, outcome, None, Some(name)));
        }
        // A Host removed while its key was checked: its line would be trust
        // no row shows. Removal marks it before taking its lines out under
        // this lock.
        let host_id = question.host_id.as_deref().unwrap_or_default();
        if locked.host_removed(host_id) {
            let mut answer = given_answer(now, given, GivenOutcome::Refused, None, Some(name));
            answer.given.advice =
                "The SSH Host was removed while its key was checked, so nothing was trusted."
                    .to_string();
            return Ok(answer);
        }
        let at = asks::now();
        let line = match AcceptedLine::new(
            name,
            &seen.key.key_type,
            &seen.key.blob,
            given,
            Via::Fingerprint,
            &at,
            host_id,
        ) {
            Ok(line) => line,
            Err(failure) => {
                let mut answer = given_answer(now, given, GivenOutcome::Refused, None, Some(name));
                answer.given.advice = format!("{failure}, so nothing was trusted.");
                return Ok(answer);
            }
        };
        // Kept as trusted first, so a failure from here on errs closed.
        locked.keep(&mut record, name, Said::Trusted(&[given.to_string()]))?;
        let before = locked.add_line(&line)?;
        // Read back as every connection reads it, or taken out again.
        let read_back = seen.located.trusted_keys()
            .is_ok_and(|keys| keys.iter().any(|key| key.fingerprint == given));
        if !read_back {
            if let Err(failure) = locked.restore(&before) {
                // Never answered while the line stays: take out every line under
                // the name, which counted for nothing before.
                locked.retire(name).map_err(|again| format!("{failure}; then {again}"))?;
            }
            return Err(format!(
                "the key for {name} was written to Dure's known_hosts but does not read back as trusted"
            ));
        }
        let known = KeyCheck::Known {
            fingerprint: seen.key.fingerprint.clone(),
            key_type: seen.key.key_type.clone(),
        };
        Ok(given_answer(known, given, GivenOutcome::Accepted, Some(at), Some(name)))
    }

    /// Keeps what an answer said about `name`, and answers whether it did. An
    /// answer whose fingerprints were not kept doesn't print them. A process
    /// that keeps no record (no Dure home) takes no fingerprint either.
    pub(super) fn remember(&self, name: &str, said: Said<'_>) -> bool {
        let Some(keys) = &self.dure_keys else {
            return true;
        };
        match keys.remember(name, said) {
            Ok(()) => true,
            Err(failure) => {
                eprintln!("[ssh] Dure's SSH key record was not updated: {failure}");
                false
            }
        }
    }

    /// Takes a key a person accepted in Dure out of its file once the person's
    /// own files hold a key for the name ([`DureKeys::retire_superseded`]).
    pub(super) fn retire_superseded(&self, known_host: &KnownHost) {
        let Some(keys) = &self.dure_keys else {
            return;
        };
        if let Err(failure) = keys.retire_superseded(known_host) {
            eprintln!("[ssh] a key Dure kept for {} was not retired: {failure}", known_host.entry);
        }
    }

    /// The check of a key of another type than the one `seen` read, where that
    /// one isn't `given`: each type this client can ask for is asked for alone,
    /// through the route again, within a bound. Answers the key that is
    /// `given`, or `check` as it was with the fingerprints of the others read.
    fn key_of_another_type(
        &self,
        question: &KeyQuestion,
        given: &str,
        check: KeyCheck,
        seen: Seen,
        deadline: std::time::Instant,
    ) -> (KeyCheck, Seen, Vec<String>) {
        let endpoint = question.endpoint();
        let saved = question.saved(&endpoint);
        let mut also_read = Vec::new();
        let algorithms = host_key_algorithms(&[]);
        let mut key_types = algorithms
            .iter()
            .map(|name| key_type_of(name))
            .collect::<Vec<_>>();
        key_types.dedup();
        for key_type in key_types {
            // Each step takes what is left, and none starts with too little.
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left < std::time::Duration::from_secs(2) {
                break;
            }
            if key_type == seen.key.key_type {
                continue;
            }
            let alias = question.ssh_config_alias.as_deref();
            let Ok(mut located) = self.locate_within(saved, alias, left) else {
                break;
            };
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let of_type = algorithms
                .iter()
                .filter(|name| key_type_of(name) == key_type);
            let asked = of_type.copied().collect::<Vec<_>>();
            let Ok(key) = read_key(&mut located, &asked, left.min(KEY_TIMEOUT)) else {
                continue;
            };
            if key.fingerprint != given {
                also_read.push(key.fingerprint);
                continue;
            }
            let trusted = located.trusted_keys().unwrap_or_default();
            let check = if trusted.contains(&key) {
                KeyCheck::Known {
                    fingerprint: key.fingerprint.clone(),
                    key_type: key.key_type.clone(),
                }
            } else {
                let case =
                    RejectedKey::of(&located.known_host, &ShownKey::from(key.clone()), &asked);
                classify(case, key.clone(), &located.known_host.entry)
            };
            return (check, Seen { located, key, asked }, Vec::new());
        }
        (check, seen, also_read)
    }

    /// [`Self::check_key`], keeping what it saw.
    fn inspect(&self, question: &KeyQuestion) -> Inspected {
        let unseen = |check| Inspected { check, seen: None };
        let endpoint = question.endpoint();
        let saved = question.saved(&endpoint);
        let alias = question.ssh_config_alias.as_deref();
        let mut located = match self.locate(saved, alias) {
            Ok(located) => located,
            Err(failure) => {
                return unseen(KeyCheck::unchecked(
                    format!(
                        "Dure could not follow the SSH configuration of {} to its server.",
                        question.name()
                    ),
                    Some(uncoded(failure)),
                ))
            }
        };
        if let Some(check) = self.stopped_at_jump_host(question, &located) {
            return unseen(check);
        }
        self.retire_superseded(&located.known_host);
        let trusted = located.trusted_keys().unwrap_or_default();
        let known_types = trusted.iter().map(|key| key.key_type.clone()).collect::<Vec<_>>();
        // As a connection asks: for the types on file first.
        let asked = host_key_algorithms(&known_types);
        let key = match read_key(&mut located, &asked, KEY_TIMEOUT) {
            Ok(key) => key,
            Err(unread) => {
                return unseen(KeyCheck::Unchecked {
                    advice: format!(
                        "{} could not be reached, so its host key was not read.",
                        question.name()
                    ),
                    detail: unread.detail,
                    unreached: unread.unreached,
                })
            }
        };
        let check = if trusted.contains(&key) {
            KeyCheck::Known {
                fingerprint: key.fingerprint.clone(),
                key_type: key.key_type.clone(),
            }
        } else if let (Some(_), Some(alias)) = (&located.same_machine, alias) {
            let advice = located.destination.moved(alias, saved).to_string();
            changed(key.clone(), ChangeReason::Moved, advice)
        } else {
            let case = RejectedKey::of(&located.known_host, &ShownKey::from(key.clone()), &asked);
            classify(case, key.clone(), &located.known_host.entry)
        };
        Inspected {
            check,
            seen: Some(Seen {
                located,
                key,
                asked,
            }),
        }
    }

    /// The check of the Host when a jump host `ssh` would not pass stops it
    /// before its server is reached.
    fn stopped_at_jump_host(&self, question: &KeyQuestion, located: &Located) -> Option<KeyCheck> {
        let (jump_host, why) = match self.untrusted_jump_host(&located.destination) {
            Ok(None) => return None,
            Ok(Some(untrusted)) => (untrusted.known_host, untrusted.why),
            Err(failure) => {
                return Some(KeyCheck::unchecked(
                    format!(
                        "Dure could not follow the SSH configuration of {} to its jump host.",
                        question.name()
                    ),
                    Some(failure),
                ))
            }
        };
        let advice = format!(
            "{}.{}",
            known_hosts::reason(&jump_host, true, &why),
            self.jump_host_note(&jump_host)
        );
        Some(match why {
            Untrusted::Unreadable(_) | Untrusted::Revoked => KeyCheck::unchecked(advice, None),
            _ => {
                let refusal = known_hosts::untrusted(&jump_host, true, &why);
                KeyCheck::Unknown {
                    fingerprint: None,
                    key_type: None,
                    command: refusal.connect().map(str::to_string),
                    advice,
                    refusal,
                }
            }
        })
    }
}

impl KeyQuestion {
    /// The registered Host's ID, where the question names one.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn host_id(&self) -> Option<&str> {
        self.host_id.as_deref()
    }

    /// Whether `label` is one Dure gives a Host the person didn't name,
    /// `user@host` or `user@host:port`: it says who logs in, not what the
    /// Host is.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn is_default_label(&self, label: &str) -> bool {
        let at = format!("{}@{}", self.user, self.host);
        label == at || label == format!("{at}:{}", self.port)
    }
}

impl Answerer<'_> {
    /// Whether the answer may still be written.
    fn may_write(&self) -> bool {
        match self {
            Self::Card => true,
            Self::Phone { may_write, .. } => may_write(),
        }
    }

    /// How an answer's advice names the Host. A phone is told the
    /// known_hosts name it showed, never the SSH config alias or the address
    /// the main window keeps.
    fn names<'a>(&'a self, question: &'a KeyQuestion) -> &'a str {
        match self {
            Self::Card => question.name(),
            Self::Phone { name, .. } => name,
        }
    }
}

impl Local {
    /// A person's answer on the card that asked about the key `fingerprint`
    /// for the registered Host `question` describes. A decline holds for that
    /// key. An accept writes the key exactly as the card showed it, after
    /// checking that the Host is still looked up under the ask's name and
    /// that the key still reads as unknown there, with the files as they are
    /// now. Nothing dials the server.
    pub(crate) fn answer_key_ask(
        &self,
        question: &KeyQuestion,
        fingerprint: &str,
        accept: bool,
    ) -> AskAnswer {
        self.answer_key_ask_by(question, fingerprint, accept, Answerer::Card)
    }

    /// The same, from `answerer`.
    pub(crate) fn answer_key_ask_by(
        &self,
        question: &KeyQuestion,
        fingerprint: &str,
        accept: bool,
        answerer: Answerer<'_>,
    ) -> AskAnswer {
        let (Some(keys), Some(host_id)) = (&self.dure_keys, question.host_id.as_deref()) else {
            return AskAnswer::Refused {
                advice: "Dure keeps no SSH keys here, so nothing was trusted.".to_string(),
            };
        };
        if !accept {
            let exact = match answerer {
                Answerer::Card => None,
                Answerer::Phone { name, since, .. } => Some((name, since)),
            };
            let decline = |locked: Locked<'_>| {
                // Waiting for the lock takes as long as whoever holds it.
                if !answerer.may_write() {
                    return Ok(false);
                }
                locked.decline(host_id, fingerprint, exact)
            };
            return match keys.lock().and_then(decline) {
                Ok(true) => AskAnswer::Declined,
                Ok(false) => AskAnswer::Stale,
                Err(failure) => {
                    eprintln!("[ssh] a declined key for {} was not kept: {failure}", question.name());
                    AskAnswer::Refused {
                        advice: "Dure could not keep the answer.".to_string(),
                    }
                }
            };
        }
        // Where the Host's connections look its key up now.
        let endpoint = question.endpoint();
        let located = match self.locate(question.saved(&endpoint), question.ssh_config_alias.as_deref()) {
            Ok(located) => located,
            Err(failure) => {
                eprintln!("[ssh] {} was not followed to its server: {}", question.name(), uncoded(failure));
                return AskAnswer::Refused {
                    advice: format!(
                        "Dure could not follow the SSH configuration of {} to its server, so \
                         nothing was trusted.",
                        answerer.names(question)
                    ),
                };
            }
        };
        self.retire_superseded(&located.known_host);
        let alias = question.ssh_config_alias.is_some();
        let answer = keys
            .lock()
            .and_then(|locked| accept_asked(&locked, located, alias, host_id, fingerprint, answerer));
        answer.unwrap_or_else(|failure| {
            eprintln!("[ssh] a key accepted for {} was not kept: {failure}", question.name());
            AskAnswer::Refused {
                advice: format!(
                    "Dure could not keep the key of {}, so nothing was trusted.",
                    answerer.names(question)
                ),
            }
        })
    }
}

/// The rest of [`Local::answer_key_ask`], under the lock.
fn accept_asked(
    locked: &Locked<'_>,
    located: Located,
    alias: bool,
    host_id: &str,
    fingerprint: &str,
    answerer: Answerer<'_>,
) -> Result<AskAnswer, String> {
    let name = located.known_host.entry.clone();
    if !answerer.may_write() {
        return Ok(AskAnswer::Stale);
    }
    // A phone names the ask it showed: the Host is looked up under that name
    // still, and the ask is the same one.
    if matches!(answerer, Answerer::Phone { name: shown, .. } if shown != name) {
        return Ok(AskAnswer::Stale);
    }
    let Some(ask) = locked.waiting(&name, host_id, fingerprint)? else {
        return Ok(AskAnswer::Stale);
    };
    let via = match answerer {
        Answerer::Card => Via::App,
        Answerer::Phone { since, .. } => {
            if ask.since != since {
                return Ok(AskAnswer::Stale);
            }
            if !asks::accepted_at_once(&ask, &locked.record()?.of(&name)) {
                return Ok(AskAnswer::CheckOnComputer);
            }
            Via::Phone
        }
    };
    let Some(key) = asked_key(&ask) else {
        locked.settle(&name)?;
        return Ok(AskAnswer::Stale);
    };
    // In the order the check asked for them.
    let algorithms = host_key_algorithms(&[]);
    let known = |asked: &String| algorithms.iter().copied().find(|name| name == asked);
    let asked = ask.asked.iter().filter_map(known).collect();
    let seen = Seen { located, key, asked };
    // As the check would read it now, with the files as they are.
    let now_read = recheck(&seen);
    let moved = alias && seen.located.same_machine.is_some();
    let mut record = locked.record()?;
    match &now_read {
        KeyCheck::Known { .. } => {
            locked.keep(&mut record, &name, Said::Trusted(&[fingerprint.to_string()]))?;
            locked.settle(&name)?;
            return Ok(AskAnswer::AlreadyTrusted);
        }
        KeyCheck::Unknown { .. } if !moved => {}
        other => {
            if let Some(said) = other.said() {
                locked.keep(&mut record, &name, said)?;
            }
            locked.settle(&name)?;
            let advice = match other {
                KeyCheck::Changed { advice, .. } | KeyCheck::Unchecked { advice, .. } => advice.clone(),
                _ => format!(
                    "{name} leads to another machine than its Host was saved with now, so nothing \
                     was trusted."
                ),
            };
            return Ok(AskAnswer::NotUnknown { advice });
        }
    }
    // A Host removed while the card stood: its line would be trust no row
    // shows.
    if locked.host_removed(host_id) {
        return Ok(AskAnswer::Refused {
            advice: "The SSH Host was removed, so nothing was trusted.".to_string(),
        });
    }
    let at = asks::now();
    let line = AcceptedLine::new(&name, &seen.key.key_type, &seen.key.blob, fingerprint, via, &at, host_id);
    let line = match line {
        Ok(line) => line,
        Err(failure) => {
            return Ok(AskAnswer::Refused {
                advice: format!("{failure}, so nothing was trusted."),
            })
        }
    };
    // Reading the key back and the Host's files took a moment.
    if !answerer.may_write() {
        return Ok(AskAnswer::Stale);
    }
    // Kept as trusted first, so a failure from here on errs closed.
    locked.keep(&mut record, &name, Said::Trusted(&[fingerprint.to_string()]))?;
    let before = locked.add_line(&line)?;
    // Read back as every connection reads it, or taken out again.
    let read_back = seen.located.trusted_keys()
        .is_ok_and(|keys| keys.iter().any(|key| key.fingerprint == fingerprint));
    if !read_back {
        if let Err(failure) = locked.restore(&before) {
            locked.retire(&name).map_err(|again| format!("{failure}; then {again}"))?;
        }
        return Err(format!(
            "the key for {name} was written to Dure's known_hosts but does not read back as trusted"
        ));
    }
    // The line stands; an ask left behind reads as trusted when answered.
    if let Err(failure) = locked.settle(&name) {
        eprintln!("[ssh] the ask for {name} was not ended: {failure}");
    }
    Ok(AskAnswer::Accepted { at })
}

/// The key an ask holds, where it reads back as the key it was kept as.
fn asked_key(ask: &Ask) -> Option<HostKey> {
    use base64::Engine as _;
    let wire = base64::engine::general_purpose::STANDARD.decode(&ask.blob).ok()?;
    HostKey::from_wire(&wire)
        .filter(|key| key.key_type == ask.key_type && key.fingerprint == ask.fingerprint)
}

/// The card for the registered Host `host_id` after `check` read the key
/// `seen` saw: an unknown key asks the person, naming `mismatch`, a
/// fingerprint given that it is not; a key that reads trusted or changed
/// ends the name's ask. A card that can't be raised is no reason to withhold
/// the check.
fn ask_about(
    locked: &Locked<'_>,
    check: &KeyCheck,
    seen: &Seen,
    host_id: &str,
    mismatch: Option<&str>,
) -> Option<AskReceipt> {
    let name = seen.name();
    let asked = match check {
        KeyCheck::Unknown {
            fingerprint: Some(shown),
            ..
        } if *shown == seen.key.fingerprint => {
            locked.ask(name, host_id, &seen.key, &seen.asked, mismatch)
        }
        KeyCheck::Known { .. } | KeyCheck::Changed { .. } => locked.settle(name).map(|()| None),
        _ => Ok(None),
    };
    asked.unwrap_or_else(|failure| {
        eprintln!("[ssh] no card asks about the key of {name}: {failure}");
        None
    })
}

impl Seen {
    /// The known_hosts name the Host's key is looked up under.
    fn name(&self) -> &str {
        &self.located.known_host.entry
    }
}

/// What the check would answer for the key `seen` saw, with the files as
/// they are now.
fn recheck(seen: &Seen) -> KeyCheck {
    let key = seen.key.clone();
    match seen.located.trusted_keys() {
        Ok(trusted) if trusted.contains(&key) => KeyCheck::Known {
            fingerprint: key.fingerprint,
            key_type: key.key_type,
        },
        _ => {
            let case = RejectedKey::of(&seen.located.known_host, &ShownKey::from(key.clone()), &seen.asked);
            classify(case, key, seen.name())
        }
    }
}

/// `check` with what became of `given`, in Dure's words.
fn given_answer(
    check: KeyCheck,
    given: &str,
    outcome: GivenOutcome,
    at: Option<String>,
    name: Option<&str>,
) -> GivenKeyCheck {
    let name = name.unwrap_or("the Host");
    let advice = match outcome {
        GivenOutcome::Accepted => format!(
            "Dure's connections and backend profiles trust this key for {name} now. It is kept \
             in Dure's own known_hosts, not in ~/.ssh; pairing a phone doesn't read it yet."
        ),
        GivenOutcome::AlreadyTrusted => {
            format!("That key is trusted for {name} already, so nothing was added.")
        }
        GivenOutcome::Mismatch => format!(
            "{name} showed a key whose fingerprint is not the one given, so nothing was trusted. \
             Check the fingerprint with whoever runs the server. One that Dure printed is never \
             taken."
        ),
        GivenOutcome::ShownBefore => format!(
            "Dure had seen {name} or that fingerprint before it was given, so it can't stand for \
             one a person checked, and nothing was trusted. A fingerprint is taken only for a \
             host Dure has never checked, connected to or shown. A person checks and accepts the \
             key."
        ),
        GivenOutcome::Replaced => format!(
            "Another key was trusted or reported for {name} before, so a new key there is never \
             taken from a fingerprint, and nothing was trusted. Ask whoever runs the server \
             whether its key changed; a person accepts the new key."
        ),
        GivenOutcome::NotUnknown => match &check {
            KeyCheck::Unchecked { .. } => {
                "The server's key could not be checked, so nothing was trusted.".to_string()
            }
            KeyCheck::Unknown { .. } => "A fingerprint stands only for the Host's own server, \
                 not for a jump host on the way, so nothing was trusted."
                .to_string(),
            _ => "A fingerprint is taken only for a server key that nothing on file says \
                 anything about, so nothing was trusted."
                .to_string(),
        },
        GivenOutcome::Refused => format!("Dure could not keep the key of {name}, so nothing was trusted."),
    };
    GivenKeyCheck {
        check,
        given: Given {
            fingerprint: given.to_string(),
            outcome,
            advice,
            at,
        },
        ask: None,
    }
}

/// Why the server's key was not read.
struct Unread {
    detail: Option<String>,
    unreached: bool,
}

/// The key the server shows when it is asked for `algorithms`, within
/// `limit`. A failure says no more of a direct socket than that it got no
/// answer, so a refused port and a silent one read alike; through a route it
/// carries what the route's proxy printed.
fn read_key(
    located: &mut Located,
    algorithms: &[&str],
    limit: Duration,
) -> Result<HostKey, Unread> {
    let route = located.destination.proxy().cloned();
    read_server_host_key(&mut located.destination, algorithms, limit).map_err(|error| Unread {
        unreached: unreached(&error, route.as_ref()),
        detail: route.map(|_| error.to_string()),
    })
}

/// Whether `error`, on the way through `route`, means that the server gave no
/// answer: no SSH session began with it, or the jump host before it gave none
/// either. A route that stopped nobody knows where, a jump host that answered
/// and a `ProxyCommand`, which may have failed on this computer, say nothing
/// of it.
pub(super) fn unreached(error: &SshTransportError, route: Option<&ProxyRoute>) -> bool {
    match error {
        SshTransportError::Connect { .. } => !matches!(route, Some(ProxyRoute::Command)),
        // Of a route, the time may have run out anywhere.
        SshTransportError::Timeout { .. } => route.is_none(),
        SshTransportError::JumpHostFailed(jump_host) => matches!(
            jump_host.failure,
            JumpHostFailure::Refused | JumpHostFailure::TimedOut | JumpHostFailure::NotFound
        ),
        _ => false,
    }
}

/// What a key that is not among the trusted ones for `name` means.
fn classify(case: RejectedKey, key: HostKey, name: &str) -> KeyCheck {
    let reason = match &case {
        // On file since the trusted keys were read.
        RejectedKey::OnFile { .. } => {
            return KeyCheck::Known {
                fingerprint: key.fingerprint,
                key_type: key.key_type,
            }
        }
        RejectedKey::Untrusted {
            why: Untrusted::Unreadable(_),
            ..
        } => return KeyCheck::unchecked(case.sentence(), None),
        RejectedKey::Untrusted {
            why: Untrusted::Revoked,
            ..
        }
        | RejectedKey::Revoked { .. } => ChangeReason::Revoked,
        RejectedKey::Other(_) => ChangeReason::Changed,
        RejectedKey::Untrusted { .. } => return unknown(case, key),
    };
    let advice = match reason {
        // Its sentence names the commands that replace the key.
        ChangeReason::Changed => format!(
            "{name} showed another host key than the one on file for it. Ask whoever runs the \
             server whether its key changed; a person replaces the old key only after they \
             confirm it."
        ),
        // These only say to ask whoever runs the server.
        _ => case.sentence(),
    };
    changed(key, reason, advice)
}

fn changed(key: HostKey, reason: ChangeReason, advice: String) -> KeyCheck {
    KeyCheck::Changed {
        fingerprint: key.fingerprint,
        key_type: key.key_type,
        reason,
        advice,
    }
}

/// A key nothing on file says anything about, with the person's command.
fn unknown(case: RejectedKey, key: HostKey) -> KeyCheck {
    let advice = case.sentence();
    match rejected(case) {
        Some(refusal) => KeyCheck::Unknown {
            fingerprint: Some(key.fingerprint),
            key_type: Some(key.key_type),
            command: refusal.connect().map(str::to_string),
            advice,
            refusal,
        },
        None => KeyCheck::unchecked(advice, None),
    }
}

/// A connection's refusal, as the sentence it carries without its code.
fn uncoded(failure: String) -> String {
    match failure.strip_prefix(known_hosts::UNTRUSTED_CODE) {
        Some(sentence) => sentence.to_string(),
        None => failure,
    }
}

/// The keys trusted for a Host, for `dure profiles add` to pin.
#[tauri::command]
pub(crate) async fn ssh_host_trusted_keys(question: KeyQuestion) -> Result<TrustedKeys, String> {
    tauri::async_runtime::spawn_blocking(move || Local::of_user().trusted_keys(&question))
        .await
        .map_err(|error| format!("ssh_host_trusted_keys_task_failed: {error}"))
}

/// What a Host's server shows, for `dure client host add` to report.
#[tauri::command]
pub(crate) async fn ssh_host_key_check(question: KeyQuestion) -> Result<AskedKeyCheck, String> {
    tauri::async_runtime::spawn_blocking(move || Local::of_user().check_key(&question))
        .await
        .map_err(|error| format!("ssh_host_key_check_task_failed: {error}"))
}

/// A person's answer on the main window's card about the key `fingerprint`
/// of the registered Host `question` describes: `accept` it, or decline it.
/// Only the main window, where the card stands, answers; the CLI's control
/// server has no way here.
#[tauri::command]
pub(crate) async fn ssh_host_key_answer<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    question: KeyQuestion,
    fingerprint: String,
    accept: bool,
) -> Result<AskAnswer, String> {
    if window.label() != crate::full_window::MAIN_WINDOW_LABEL {
        return Err("ssh_host_key_answer_refused: a key is answered on the main window's card".to_string());
    }
    if !is_sha256_fingerprint(&fingerprint) || question.host_id.is_none() {
        return Err("ssh_host_key_answer_invalid: the card names a Host and a SHA256 fingerprint".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        Local::of_user().answer_key_ask(&question, &fingerprint, accept)
    })
    .await
    .map_err(|error| format!("ssh_host_key_answer_task_failed: {error}"))
}

/// What a Host's server shows, and the key trusted from now on where it
/// matches `fingerprint` as a first key, for `dure client host add
/// --fingerprint` and `dure client host key --fingerprint`. Nothing else
/// accepts a key.
#[tauri::command]
pub(crate) async fn ssh_host_key_given(
    question: KeyQuestion,
    fingerprint: String,
) -> Result<GivenKeyCheck, String> {
    if !is_sha256_fingerprint(&fingerprint) {
        return Err(
            "ssh_host_fingerprint_invalid: give the key's SHA256 fingerprint as `ssh-keygen -l` \
             prints it, SHA256: and 43 characters"
                .to_string(),
        );
    }
    tauri::async_runtime::spawn_blocking(move || {
        Local::of_user().check_given_key(&question, &fingerprint)
    })
    .await
    .map_err(|error| format!("ssh_host_key_given_task_failed: {error}"))
}
