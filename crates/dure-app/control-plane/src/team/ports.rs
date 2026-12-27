//! What a host gives the rules that only a running host has: the time, and
//! a check of the signatures members send. The store gives new ids itself.

use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};

use dure_team::identity::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};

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

/// What checks the signatures members send: Ed25519 with `ring`, the one
/// implementation the contract names (D0 1.1). A host holds no member's
/// private key, so it signs nothing.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HostKeys;

impl IdentityKeys for HostKeys {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        holds(key, input.as_bytes(), signature)
    }

    fn sign(&self, _key: &PublicKey, _input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        Err(KeyUnavailable)
    }
}

/// A key that belongs to nobody the host knows, checked where none is on
/// record so that a hello takes the same work whether or not it names one:
/// a real Ed25519 key, so its check goes as far as any other's. Its private
/// half is no secret, and no device or invite is ever given it.
pub(crate) fn stand_in() -> PublicKey {
    static KEY: LazyLock<PublicKey> = LazyLock::new(|| {
        let pair =
            Ed25519KeyPair::from_seed_unchecked(&[0x5a; 32]).expect("any 32 bytes are a seed");
        let public: [u8; 32] = pair
            .public_key()
            .as_ref()
            .try_into()
            .expect("an Ed25519 public key is 32 bytes");
        PublicKey::from_bytes(public).expect("a key made from a seed is a key")
    });
    *KEY
}

/// Whether `signature` is Ed25519's over `message` by the holder of `key`.
/// A [`PublicKey`] is never of small order nor spelled other than the one
/// canonical way, under which plain Ed25519 takes signatures anybody can
/// make: that is refused before a key gets here.
pub(crate) fn holds(key: &PublicKey, message: &[u8], signature: &Signature) -> bool {
    UnparsedPublicKey::new(&ED25519, key.as_bytes())
        .verify(message, signature.as_bytes())
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_team::identity::{Credential, HostFingerprint, LogEntry, MembershipLog, Session};
    use serde_json::Value;

    /// The stand-in is a key like any other, and opens nothing a device
    /// signed with its own.
    #[test]
    fn the_stand_in_is_a_key_that_opens_nothing() {
        use dure_team::id::{DeviceId, OrgId};
        use dure_team::identity::Opener;
        let stand_in = stand_in();
        assert_eq!(stand_in, super::stand_in());
        let session = Session {
            organization: OrgId::new("org-harbor").unwrap(),
            host: HostFingerprint::new([3; 32]),
            exported: [7; 32],
        };
        let opener = Opener::Device(DeviceId::new("mdev-1").unwrap());
        let signature = Signature::new([9; 64]);
        let credential = Credential { opener, signature };
        assert!(!credential.opens(&session, &stand_in, &HostKeys));

        // A device's own signature, which its own key opens.
        let pair = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
        let device = PublicKey::from_bytes(pair.public_key().as_ref().try_into().unwrap()).unwrap();
        let input = credential.opener.signing_input(&session);
        let signed: [u8; 64] = pair.sign(input.as_bytes()).as_ref().try_into().unwrap();
        let credential = Credential {
            signature: Signature::new(signed),
            ..credential
        };
        assert!(credential.opens(&session, &device, &HostKeys));
        assert!(!credential.opens(&session, &stand_in, &HostKeys));
    }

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
}
