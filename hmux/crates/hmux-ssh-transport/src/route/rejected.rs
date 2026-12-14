//! What it means that a server's key was refused, and what a person does about
//! it, from what is on file now.

use super::known_host::{KnownHost, OtherHostKey};
use super::trusted::{HostKey, Untrusted, filed_at, is_revoked, trusted_keys};
use crate::session::key_type_of;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;

/// Keeps a key a connection refused: Dure's file of accepted keys the client
/// read, the known_hosts name the Host was saved under, and the key's
/// fingerprint. Answers whether it was kept.
pub type RejectedKeyReport = fn(&Path, &str, &str) -> bool;

static REPORT: OnceLock<RejectedKeyReport> = OnceLock::new();

/// Sets, once per process, what keeps each key a russh connection refuses
/// before the refusal is worded. The desktop keeps them, so a fingerprint a
/// refusal prints never stands for one a person gave; one it could not keep
/// is left out of the refusal.
pub fn report_rejected_keys_to(report: RejectedKeyReport) {
    let _ = REPORT.set(report);
}

/// Whether the refused key `fingerprint` may be printed: it was kept. A
/// process that set nothing to keep it prints none.
pub(crate) fn keep_rejected(accepted_keys: &Path, name: &str, fingerprint: &str) -> bool {
    REPORT
        .get()
        .is_some_and(|report| report(accepted_keys, name, fingerprint))
}

/// The key a server showed, as far as the client read it.
#[derive(Clone, Debug, Default)]
pub struct ShownKey {
    /// Such as `ssh-ed25519`.
    pub key_type: Option<String>,
    /// `SHA256:` and the key's digest in unpadded base64.
    pub fingerprint: Option<String>,
    /// The key itself, which a binary revocation list is asked about.
    pub key: Option<Box<HostKey>>,
    /// Whether `ssh` refused it as a revoked one, where `ssh` is the client.
    pub revoked: bool,
}

impl From<HostKey> for ShownKey {
    fn from(key: HostKey) -> Self {
        Self {
            key_type: Some(key.key_type.clone()),
            fingerprint: Some(key.fingerprint.clone()),
            key: Some(Box::new(key)),
            revoked: false,
        }
    }
}

/// Why the key a server showed was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RejectedKey {
    /// Another key is on file for it.
    Other(OtherHostKey),
    /// No key is on file that says anything about it.
    Untrusted {
        known_host: Box<KnownHost>,
        why: Untrusted,
    },
    /// The key it showed is marked as revoked, whatever else is on file.
    Revoked { name: String },
    /// The key it showed is on file. The request was made with other keys.
    OnFile { name: String },
}

impl RejectedKey {
    /// The case of a server known as `known_host` that showed `shown` to a
    /// client that asked for the host key algorithms `asked`, in their order.
    #[must_use]
    pub fn of<T: AsRef<str>>(known_host: &KnownHost, shown: &ShownKey, asked: &[T]) -> Self {
        let name = known_host.entry.clone();
        match is_revoked(shown, known_host) {
            Ok(true) => return Self::Revoked { name },
            Ok(false) => {}
            Err(why) => return Self::untrusted(known_host.clone(), why),
        }
        let is_shown = |key: &HostKey| Some(&key.fingerprint) == shown.fingerprint.as_ref();
        if trusted_keys(known_host).is_ok_and(|keys| keys.iter().any(is_shown)) {
            return Self::OnFile { name };
        }
        // `ssh` reads the name without its port only for a key that matches.
        // Any other server on that port is new to it, and a key filed without
        // the port is another server's to keep.
        let known_host = KnownHost {
            entry_without_port: None,
            ..known_host.clone()
        };
        let keys = match trusted_keys(&known_host) {
            Ok(keys) => keys,
            Err(why) => return Self::untrusted(known_host, why),
        };
        let types = keys
            .into_iter()
            .map(|key| key.key_type)
            .collect::<BTreeSet<_>>();
        let shown_type = shown.key_type.as_deref();
        let rank = |key_type: &str| {
            asked
                .iter()
                .position(|algorithm| key_type_of(algorithm.as_ref()) == key_type)
        };
        // A server shows the first type it is asked for and has, so it has none
        // that came before. `ssh` would not find a key on file there either.
        let gone = |known: &String| {
            rank(known)
                .zip(shown_type.and_then(rank))
                .is_some_and(|(known, shown)| known < shown)
        };
        let changed =
            shown_type.is_some_and(|shown| types.contains(shown)) || types.iter().all(gone);
        Self::Other(if changed {
            OtherHostKey::changed(&known_host, &filed_at(&known_host).unwrap_or_default())
        } else {
            OtherHostKey::another_type(&known_host, shown_type, &types)
        })
    }

    fn untrusted(known_host: KnownHost, why: Untrusted) -> Self {
        Self::Untrusted {
            known_host: Box::new(known_host),
            why,
        }
    }

    /// What to do, in English.
    #[must_use]
    pub fn sentence(&self) -> String {
        match self {
            Self::Other(other) => other.sentence(),
            Self::Untrusted { known_host, why } => {
                format!("{}.", why.reason(&known_host.entry, known_host))
            }
            Self::Revoked { name } => format!(
                "{name} showed a host key that is marked as revoked on this computer. Ask whoever \
                 runs the server for its new key."
            ),
            Self::OnFile { name } => format!(
                "That key is on file for {name} now, but this request was made with other keys."
            ),
        }
    }
}
