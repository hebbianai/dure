//! Whether a Host's key is trusted, asked before anything logs in to it.
//!
//! `dure client host add` reports it with a new Host, and `dure profiles add`
//! pins the keys it lists. Both ask the app, so they get the answer every
//! connection to the Host gets: where OpenSSH sends it, and the keys OpenSSH
//! trusts for it there ([`Local::locate`]). Nothing logs in to the Host. A
//! Host behind a jump host is reached through it, which logs in to the jump
//! host as every connection does.
//!
//! What an answer says is written here: text a route's proxy printed travels
//! apart from it, as `detail`, and a changed key comes with no command, since
//! only whoever runs the server can say what to do about it.
//!
//! Only one thing here stores a key: a fingerprint given on the command line
//! that the server's key matches, for a first key only, in Dure's own
//! known_hosts ([`super::accepted`]). What every answer printed or trusted is
//! kept for that rule.

use super::accepted::{is_sha256_fingerprint, AcceptedLine, Said, Via};
use super::known_hosts;
use super::refusal::{rejected, HostRefusal};
use super::route::{open_stream, saved_host, Local, Located};
use super::SESSION_TIMEOUT_MS;
use hmux_ssh_transport::{
    trusted_keys, HostKey, RejectedKey, SavedHost, ShownKey, SshEndpoint, Untrusted,
};
use serde::{Deserialize, Serialize};
use ssh2::Session;

/// A Host as a question about its key sees it: where it is and how it is
/// reached, never how it logs in.
#[derive(Debug, Deserialize)]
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
    /// The Host's ID, written beside a key accepted for it.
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
            self.known_hosts_name.as_deref(),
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
    /// printed it.
    Unchecked {
        advice: String,
        detail: Option<String>,
    },
}

impl KeyCheck {
    fn unchecked(advice: String, detail: Option<String>) -> Self {
        Self::Unchecked { advice, detail }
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

/// A key check for a fingerprint given on the command line, and what became
/// of that fingerprint.
#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct GivenKeyCheck {
    #[serde(flatten)]
    check: KeyCheck,
    given: Given,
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
    /// Dure printed that fingerprint for the name before it was given.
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
        match trusted_on_file(&located) {
            Ok(keys) => {
                let fingerprints = keys.iter().map(|key| key.fingerprint.clone()).collect::<Vec<_>>();
                self.remember(&located.known_host.entry, Said::Trusted(&fingerprints));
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
    pub(crate) fn check_key(&self, question: &KeyQuestion) -> KeyCheck {
        let Inspected { check, seen } = self.inspect(question);
        if let (Some(seen), Some(said)) = (&seen, check.said()) {
            self.remember(&seen.located.known_host.entry, said);
        }
        check
    }

    /// [`Self::check_key`], then the key the server showed is trusted from now
    /// on where it matches `given` and is a first key for its name: nothing is
    /// on file for it, nothing was trusted or reported changed for it before,
    /// and Dure has not printed `given` for it before it was given.
    pub(crate) fn check_given_key(&self, question: &KeyQuestion, given: &str) -> GivenKeyCheck {
        let Inspected { check, seen } = self.inspect(question);
        let Some(seen) = seen else {
            return given_answer(check, given, GivenOutcome::NotUnknown, None, None);
        };
        let Some(keys) = &self.dure_keys else {
            return given_answer(check, given, GivenOutcome::Refused, None, Some(seen.name()));
        };
        match keys.lock().and_then(|locked| self.take_given(&locked, check, &seen, question, given)) {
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

    /// The rest of [`Self::check_given_key`], under the lock: the record and
    /// both files are read again here, so nothing another writer did since the
    /// check is missed.
    fn take_given(
        &self,
        locked: &super::accepted::Locked<'_>,
        check: KeyCheck,
        seen: &Seen,
        question: &KeyQuestion,
        given: &str,
    ) -> Result<GivenKeyCheck, String> {
        let name = seen.name();
        let mut record = locked.record()?;
        let before = record.of(name);
        let printed = record.printed(given);
        let shown = &seen.key.fingerprint;
        if let Some(said) = check.said() {
            locked.keep(&mut record, name, said)?;
        }
        let outcome = match &check {
            KeyCheck::Known { fingerprint, .. } if fingerprint == given => GivenOutcome::AlreadyTrusted,
            _ if shown != given => GivenOutcome::Mismatch,
            KeyCheck::Unknown { .. } if before.replaces() => GivenOutcome::Replaced,
            KeyCheck::Unknown { .. } if printed => GivenOutcome::ShownBefore,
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
        let at = crate::telemetry::sender::rfc3339_utc(std::time::SystemTime::now());
        let line = match AcceptedLine::new(
            name,
            &seen.key.key_type,
            &seen.key.blob,
            given,
            Via::Fingerprint,
            &at,
            question.host_id.as_deref(),
        ) {
            Ok(line) => line,
            Err(failure) => {
                let mut answer = given_answer(now, given, GivenOutcome::Refused, None, Some(name));
                answer.given.advice = format!("{failure}, so nothing was trusted.");
                return Ok(answer);
            }
        };
        let before = locked.add_line(&line)?;
        // Read back as every connection reads it, or taken out again.
        let read_back = trusted_on_file(&seen.located)
            .is_ok_and(|keys| keys.iter().any(|key| key.fingerprint == given));
        if !read_back {
            locked.restore(&before)?;
            return Err(format!(
                "the key for {name} was written to Dure's known_hosts but does not read back as trusted"
            ));
        }
        locked.keep(&mut record, name, Said::Trusted(&[given.to_string()]))?;
        let known = KeyCheck::Known {
            fingerprint: seen.key.fingerprint.clone(),
            key_type: seen.key.key_type.clone(),
        };
        Ok(given_answer(known, given, GivenOutcome::Accepted, Some(at), Some(name)))
    }

    /// Keeps what an answer said about `name`. A connection never fails for
    /// it: what is not kept only takes a fingerprint from the command line
    /// where none should be, which the next answer's keeping refuses again.
    pub(super) fn remember(&self, name: &str, said: Said<'_>) {
        if let Some(keys) = &self.dure_keys {
            if let Err(failure) = keys.remember(name, said) {
                eprintln!("[ssh] Dure's SSH key record was not updated: {failure}");
            }
        }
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
        let trusted = trusted_on_file(&located).unwrap_or_default();
        let known_types = trusted.iter().map(|key| key.key_type.clone()).collect::<Vec<_>>();
        let (key, asked) = match shown_key(&mut located, &known_types) {
            Ok(shown) => shown,
            Err(detail) => {
                return unseen(KeyCheck::unchecked(
                    format!(
                        "{} could not be reached, so its host key was not read.",
                        question.name()
                    ),
                    detail,
                ))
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
            Ok(Some(untrusted)) => untrusted,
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
        let advice = format!("{}.", known_hosts::reason(&jump_host, true, &why));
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

/// The keys on file for where the Host goes now: those of the machine it was
/// saved with, where its alias leads elsewhere.
fn trusted_on_file(located: &Located) -> Result<Vec<HostKey>, Untrusted> {
    let mut keys = trusted_keys(&located.known_host)?;
    if let Some(same_machine) = &located.same_machine {
        keys.retain(|key| same_machine.contains(&key.fingerprint));
    }
    Ok(keys)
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
    match trusted_on_file(&seen.located) {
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
            "Dure trusts this key for {name} now. It is kept in Dure's own known_hosts, not in \
             ~/.ssh."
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
            "Dure printed that fingerprint before it was given, so it can't stand for one a \
             person checked, and nothing was trusted for {name}. A person checks and accepts the \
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
    }
}

/// The key the server shows, asked for the types on file first as a
/// connection asks, and the algorithms asked for. The session ends after the
/// key exchange, before any authentication. A failure says nothing of a direct
/// socket, so a refused port and a silent one read alike; through a route it
/// carries what the route's proxy printed.
fn shown_key(
    located: &mut Located,
    known_types: &[String],
) -> Result<(HostKey, Vec<&'static str>), Option<String>> {
    let routed = located.destination.proxy().is_some();
    let detail = |failure: String| routed.then_some(failure);
    let mut session = Session::new().map_err(|error| detail(error.to_string()))?;
    let (proxy, asked) =
        open_stream(&mut session, &mut located.destination, known_types).map_err(detail)?;
    session.set_timeout(SESSION_TIMEOUT_MS);
    let handshake = session.handshake().map_err(|error| {
        let failure = format!("handshake: {error}");
        proxy.as_ref().map_or(failure.clone(), |proxy| proxy.explain(failure))
    });
    let key = handshake.and_then(|()| {
        let (key, _) = session
            .host_key()
            .ok_or_else(|| "ssh host key is unavailable after handshake".to_string())?;
        HostKey::from_wire(key).ok_or_else(|| "the server's host key could not be read".to_string())
    });
    let _ = session.disconnect(None, "host key checked", None);
    Ok((key.map_err(detail)?, asked))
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
pub(crate) async fn ssh_host_key_check(question: KeyQuestion) -> Result<KeyCheck, String> {
    tauri::async_runtime::spawn_blocking(move || Local::of_user().check_key(&question))
        .await
        .map_err(|error| format!("ssh_host_key_check_task_failed: {error}"))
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
