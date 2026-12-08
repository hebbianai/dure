//! What a host gives the rules that only a running host has: the time, new
//! ids, and a check of the signatures members send.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use dure_team::host::IdSource;
use dure_team::id::{AttachmentId, DeliveryId, OrgId, PrincipalId, RelationId, ResourceId};
use dure_team::identity::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use ring::signature::{ED25519, UnparsedPublicKey};

/// The time, in Unix milliseconds, as this host reads it.
pub(crate) type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// This computer's wall clock. A time before 1970 reads as 0, one past what
/// fits as the last that does.
pub(crate) fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            })
    })
}

/// Ids from the operating system's random generator. An id says nothing of
/// when a record was made or how many came before it, so a member who sees
/// one learns nothing of what they may not read.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RandomIds;

/// Bytes of randomness in an id: as many as a collision would need to be
/// guessed.
const ID_BYTES: usize = 16;

impl RandomIds {
    /// A new organization's id.
    pub(crate) fn organization() -> Result<OrgId, getrandom::Error> {
        Ok(OrgId::new(fresh("org")?).expect("a prefix and hex digits are an id"))
    }

    /// An id for a record made while a request is served. The rules take no
    /// failure here; the generator of a working system does not fail, and
    /// should it, the one request it was for fails whole and others go on.
    fn next(prefix: &str) -> String {
        fresh(prefix).expect("the operating system's random generator works")
    }
}

fn fresh(prefix: &str) -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; ID_BYTES];
    getrandom::fill(&mut bytes)?;
    let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{prefix}-{digits}"))
}

impl IdSource for RandomIds {
    fn relation(&mut self) -> RelationId {
        RelationId::new(Self::next("rel")).expect("a prefix and hex digits are an id")
    }

    fn conversation(&mut self) -> ResourceId {
        ResourceId::new(Self::next("cnv")).expect("a prefix and hex digits are an id")
    }

    fn principal(&mut self) -> PrincipalId {
        PrincipalId::new(Self::next("prn")).expect("a prefix and hex digits are an id")
    }

    fn message(&mut self) -> ResourceId {
        ResourceId::new(Self::next("msg")).expect("a prefix and hex digits are an id")
    }

    fn delivery(&mut self) -> DeliveryId {
        DeliveryId::new(Self::next("dlv")).expect("a prefix and hex digits are an id")
    }

    fn attachment(&mut self) -> AttachmentId {
        AttachmentId::new(Self::next("att")).expect("a prefix and hex digits are an id")
    }
}

/// What checks the signatures members send: Ed25519 with `ring`, the one
/// implementation the contract names (D0 1.1). A host holds no member's
/// private key, so it signs nothing.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the rules ask it once the membership core's host takes keys (#1402)"
    )
)]
pub(crate) struct HostKeys;

impl IdentityKeys for HostKeys {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        holds(key, input.as_bytes(), signature)
    }

    fn sign(&self, _key: &PublicKey, _input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        Err(KeyUnavailable)
    }
}

/// Whether `signature` is Ed25519's over `message` by the holder of `key`.
/// A [`PublicKey`] is never of small order nor spelled other than the one
/// canonical way, under which plain Ed25519 takes signatures anybody can
/// make: that is refused before a key gets here.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "asked through `HostKeys`, which nothing builds yet"
    )
)]
fn holds(key: &PublicKey, message: &[u8], signature: &Signature) -> bool {
    UnparsedPublicKey::new(&ED25519, key.as_bytes())
        .verify(message, signature.as_bytes())
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_team::identity::{Credential, HostFingerprint, LogEntry, MembershipLog, Session};
    use serde_json::Value;

    /// The contract's vectors (#1403), signed with real Ed25519 by their
    /// generator. The core reads them without cryptography; this host
    /// checks them with it.
    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../team/testdata/identity-v1.json"))
            .expect("the vectors read")
    }

    fn bytes(hex: &Value) -> Vec<u8> {
        let hex = hex.as_str().expect("hex text");
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
            .collect()
    }

    fn key(hex: &Value) -> PublicKey {
        serde_json::from_value(hex.clone()).expect("a key")
    }

    fn signature(hex: &Value) -> Signature {
        serde_json::from_value(hex.clone()).expect("a signature")
    }

    fn named_keys(vectors: &Value) -> Vec<(String, PublicKey)> {
        let keys = vectors["keys"].as_object().expect("the keys");
        keys.iter()
            .map(|(name, held)| (name.clone(), key(&held["public"])))
            .collect()
    }

    #[test]
    fn a_signature_holds_for_the_key_that_made_it_and_for_no_other() {
        let vectors = vectors();
        let keys = named_keys(&vectors);
        let made: Vec<&Value> = ["signed", "signatures"]
            .iter()
            .flat_map(|part| vectors[*part].as_array().expect("a list"))
            .collect();
        assert!(
            made.len() > 100,
            "the vectors hold {} signatures",
            made.len()
        );
        for case in made {
            let (input, signed) = (bytes(&case["input"]), signature(&case["signature"]));
            for (name, public) in &keys {
                assert_eq!(
                    holds(public, &input, &signed),
                    case["by"] == name.as_str(),
                    "{name}: {}",
                    case["input"]
                );
            }
        }
    }

    #[test]
    fn a_signature_never_holds_for_the_same_fields_under_another_label() {
        let vectors = vectors();
        let keys: std::collections::BTreeMap<_, _> = named_keys(&vectors).into_iter().collect();
        for case in vectors["signed"].as_array().expect("a list") {
            let by = &keys[case["by"].as_str().expect("a name")];
            let relabelled = &case["relabelled"];
            let (input, signed) = (bytes(&case["input"]), signature(&case["signature"]));
            let (other, other_signed) = (
                bytes(&relabelled["input"]),
                signature(&relabelled["signature"]),
            );
            assert!(holds(by, &other, &other_signed), "{}", case["case"]);
            assert!(!holds(by, &input, &other_signed), "{}", case["case"]);
            assert!(!holds(by, &other, &signed), "{}", case["case"]);
        }
    }

    /// Plain Ed25519 takes a signature anyone can make under a weak key.
    /// None reaches the port: a key is refused as one when it is read.
    #[test]
    fn a_weak_key_never_reaches_the_check() {
        let vectors = vectors();
        let forged = &vectors["weakKeys"]["forged"];
        let weak = bytes(&forged["key"]);
        let input = bytes(&vectors["signed"][0]["input"]);
        let plain = UnparsedPublicKey::new(&ED25519, &weak)
            .verify(&input, &bytes(&forged["signature"]))
            .is_ok();
        assert!(plain, "the forgery the contract's key test exists for");
        for refused in vectors["weakKeys"]["refused"].as_array().expect("a list") {
            let read: Result<PublicKey, _> = serde_json::from_value(refused.clone());
            assert!(read.is_err(), "{refused}");
        }
    }

    /// Through the port, as the rules ask it: the contract's membership log
    /// holds entry by entry under real signatures, and not with one of them
    /// changed.
    #[test]
    fn the_membership_log_holds_through_the_port() {
        let vectors = vectors();
        let organization = serde_json::from_value(vectors["organization"].clone()).expect("an id");
        let root = key(&vectors["rootKey"]);
        let entries: Vec<LogEntry> =
            serde_json::from_value(vectors["log"].clone()).expect("the log");
        let mut log = MembershipLog::default();
        log.extend(&organization, &root, &HostKeys, &entries)
            .expect("the log holds");

        let mut changed = vectors["log"].clone();
        let last = changed
            .as_array_mut()
            .expect("a list")
            .last_mut()
            .expect("an entry");
        let mut signed = last["signature"].as_str().expect("hex").to_string();
        let flipped = if signed.starts_with('0') { "1" } else { "0" };
        signed.replace_range(..1, flipped);
        last["signature"] = Value::String(signed);
        let entries: Vec<LogEntry> = serde_json::from_value(changed).expect("the log");
        let mut log = MembershipLog::default();
        assert!(
            log.extend(&organization, &root, &HostKeys, &entries)
                .is_err()
        );
    }

    /// A member's hello, as the gate will check it: the device credential
    /// opens the session it was made for, under the key the host has for
    /// that device, and no other session. The host cannot make one.
    #[test]
    fn a_device_credential_opens_its_own_session_and_the_host_makes_none() {
        let vectors = vectors();
        let case = &vectors["signed"][0];
        assert_eq!(case["label"], "dure-team-dk1:1");
        let credential =
            Credential::parse(case["token"].as_str().expect("a token")).expect("a credential");
        let exported = |hex: &Value| -> [u8; 32] { bytes(hex).try_into().expect("32 bytes") };
        let session = Session {
            organization: serde_json::from_value(vectors["organization"].clone()).expect("an id"),
            host: HostFingerprint::new(exported(&case["fields"]["host"])),
            exported: exported(&case["fields"]["exported"]),
        };
        let device = key(&vectors["keys"][case["by"].as_str().expect("a name")]["public"]);
        assert!(credential.opens(&session, &device, &HostKeys));

        let another = Session {
            exported: exported(&case["changed"]["exported"][0]),
            ..session.clone()
        };
        assert!(!credential.opens(&another, &device, &HostKeys));
        let made = Credential::sign(credential.opener.clone(), &session, &HostKeys, &device);
        assert_eq!(made.map(|_| ()), Err(KeyUnavailable));
    }

    #[test]
    fn ids_are_well_formed_and_never_repeat() {
        let mut ids = RandomIds;
        let made = [
            ids.relation().to_string(),
            ids.conversation().to_string(),
            ids.principal().to_string(),
            ids.message().to_string(),
            ids.delivery().to_string(),
            ids.attachment().to_string(),
            RandomIds::organization().expect("an id").to_string(),
        ];
        for (made, prefix) in made
            .iter()
            .zip(["rel", "cnv", "prn", "msg", "dlv", "att", "org"])
        {
            let digits = made.strip_prefix(&format!("{prefix}-")).expect(made);
            assert_eq!(digits.len(), ID_BYTES * 2, "{made}");
            assert!(
                digits.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "{made}"
            );
        }
        let again: std::collections::BTreeSet<_> =
            (0..1_000).map(|_| ids.message().to_string()).collect();
        assert_eq!(again.len(), 1_000);
    }
}
