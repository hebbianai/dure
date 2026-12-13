//! Whether a Host's key is trusted, asked before anything logs in to it.
//!
//! `dure client host add` reports it with a new Host, and `dure profiles add`
//! pins the keys it lists. Both ask the app, so they get the answer every
//! connection to the Host gets: where OpenSSH sends it, and the keys OpenSSH
//! trusts for it there ([`Local::locate`]). Nothing here trusts or stores a
//! key, and nothing logs in to the Host. A Host behind a jump host is reached
//! through it, which logs in to the jump host as every connection does.

use super::known_hosts;
use super::refusal::{rejected, HostRefusal};
use super::route::{endpoint_of, open_stream, saved_of, Local, Located};
use super::{SshOptions, SESSION_TIMEOUT_MS};
use hmux_ssh_transport::{trusted_keys, HostKey, RejectedKey, ShownKey, Untrusted};
use serde::Serialize;
use ssh2::Session;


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
    /// Another key is on file, or the key it showed is revoked. Whoever runs
    /// the server says whether it changed. There is no one command: the old
    /// key goes first, which `advice` and `refusal` say how to do.
    Changed {
        fingerprint: String,
        key_type: String,
        advice: String,
        refusal: Option<HostRefusal>,
    },
    /// Its key could not be read, for `advice`'s reason.
    Unchecked { advice: String },
}

impl Local {
    /// The keys OpenSSH accepts for `opts`' Host without asking, where every
    /// connection to it looks them up.
    pub(crate) fn trusted_keys(&self, opts: &SshOptions) -> TrustedKeys {
        let endpoint = endpoint_of(opts);
        let saved = saved_of(opts, &endpoint);
        let located = match self.locate(saved, opts.ssh_config_alias.as_deref()) {
            Ok(located) => located,
            Err(failure) => {
                return TrustedKeys::Untrusted {
                    advice: uncoded(failure),
                    refusal: None,
                }
            }
        };
        match trusted_on_file(&located) {
            Ok(keys) => TrustedKeys::Trusted {
                keys: keys.into_iter().map(TrustedKey::from).collect(),
            },
            Err(why) => TrustedKeys::Untrusted {
                advice: format!("{}.", known_hosts::reason(&located.known_host, false, &why)),
                refusal: Some(known_hosts::untrusted(&located.known_host, false, &why)),
            },
        }
    }

    /// The key `opts`' Host's server shows now, read by a handshake that ends
    /// before anything logs in, and whether it is trusted.
    pub(crate) fn check_key(&self, opts: &SshOptions) -> KeyCheck {
        let endpoint = endpoint_of(opts);
        let saved = saved_of(opts, &endpoint);
        let mut located = match self.locate(saved, opts.ssh_config_alias.as_deref()) {
            Ok(located) => located,
            Err(failure) => {
                return KeyCheck::Unchecked {
                    advice: uncoded(failure),
                }
            }
        };
        if let Some(check) = self.stopped_at_jump_host(&located) {
            return check;
        }
        let trusted = trusted_on_file(&located).unwrap_or_default();
        let known_types = trusted.iter().map(|key| key.key_type.clone()).collect::<Vec<_>>();
        let (key, asked) = match shown_key(&mut located, &known_types) {
            Ok(shown) => shown,
            Err(advice) => return KeyCheck::Unchecked { advice },
        };
        if trusted.contains(&key) {
            return KeyCheck::Known {
                fingerprint: key.fingerprint,
                key_type: key.key_type,
            };
        }
        if let (Some(_), Some(alias)) = (&located.same_machine, opts.ssh_config_alias.as_deref()) {
            // The alias leads to another machine than the Host was saved with.
            return KeyCheck::Changed {
                fingerprint: key.fingerprint,
                key_type: key.key_type,
                advice: located.destination.moved(alias, saved).to_string(),
                refusal: None,
            };
        }
        let case = RejectedKey::of(&located.known_host, &ShownKey::from(key.clone()), &asked);
        classify(case, key)
    }

    /// The check of the Host when a jump host `ssh` would not pass stops it
    /// before its server is reached.
    fn stopped_at_jump_host(&self, located: &Located) -> Option<KeyCheck> {
        let (jump_host, why) = match self.untrusted_jump_host(&located.destination) {
            Ok(None) => return None,
            Ok(Some(untrusted)) => untrusted,
            Err(advice) => return Some(KeyCheck::Unchecked { advice }),
        };
        let advice = format!("{}.", known_hosts::reason(&jump_host, true, &why));
        Some(match why {
            Untrusted::Unreadable(_) | Untrusted::Revoked => KeyCheck::Unchecked { advice },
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

/// The key the server shows, asked for the types on file first as a
/// connection asks, and the algorithms asked for. The session ends after the
/// key exchange, before any authentication.
fn shown_key(
    located: &mut Located,
    known_types: &[String],
) -> Result<(HostKey, Vec<&'static str>), String> {
    let mut session = Session::new().map_err(|error| error.to_string())?;
    let (proxy, asked) = open_stream(&mut session, &mut located.destination, known_types)?;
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
    Ok((key?, asked))
}

/// What a key that is not among the trusted ones means.
fn classify(case: RejectedKey, key: HostKey) -> KeyCheck {
    let advice = case.sentence();
    let unknown = match &case {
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
        } => return KeyCheck::Unchecked { advice },
        RejectedKey::Untrusted { why, .. } => *why != Untrusted::Revoked,
        RejectedKey::Other(_) | RejectedKey::Revoked { .. } => false,
    };
    match rejected(case) {
        Some(refusal) if unknown => KeyCheck::Unknown {
            fingerprint: Some(key.fingerprint),
            key_type: Some(key.key_type),
            command: refusal.connect().map(str::to_string),
            advice,
            refusal,
        },
        refusal => KeyCheck::Changed {
            fingerprint: key.fingerprint,
            key_type: key.key_type,
            advice,
            refusal,
        },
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
pub(crate) async fn ssh_host_trusted_keys(opts: SshOptions) -> Result<TrustedKeys, String> {
    tauri::async_runtime::spawn_blocking(move || Local::of_user().trusted_keys(&opts))
        .await
        .map_err(|error| format!("ssh_host_trusted_keys_task_failed: {error}"))
}

/// What a Host's server shows, for `dure client host add` to report.
#[tauri::command]
pub(crate) async fn ssh_host_key_check(opts: SshOptions) -> Result<KeyCheck, String> {
    tauri::async_runtime::spawn_blocking(move || Local::of_user().check_key(&opts))
        .await
        .map_err(|error| format!("ssh_host_key_check_task_failed: {error}"))
}
