//! What a backend profile's pinned copy of host keys holds
//! (`<Dure home>/backend-ssh/<profile>.known_hosts`).
//!
//! The app writes a copy from the keys it trusts for the profile's Host
//! (`src-tauri/src/ssh/trust/profile_pin.rs`, #2232), and an older CLI writes
//! the same bytes itself (`cli/lib/backend-ssh-options.mjs`). The bytes
//! matter beyond the keys: this computer's backend seals their digest into
//! each consent for a remote backend's messages, so a copy pinned again with
//! the same keys keeps every consent. `testdata/profile-pins.json` holds both
//! writers to the same bytes.
//!
//! A key Dure stops trusting stays in a copy as a comment naming it, so a
//! copy can be left pinning nothing. Every reader refuses such a copy with
//! its own code rather than dialling a server no key vouches for.

use std::collections::BTreeSet;

/// The copy that pins `keys`, each a key type and its base64 blob, filed
/// under the known_hosts name `name`: one line each, in the order given.
pub fn pinned_copy<'a>(name: &str, keys: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    keys.into_iter()
        .map(|(key_type, blob)| format!("{name} {key_type} {blob}\n"))
        .collect()
}

/// One plain host key, as a copy pins it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedKey {
    /// Such as `ssh-ed25519`.
    pub key_type: String,
    /// The key itself, in base64.
    pub blob: String,
}

/// The types of key OpenSSH asks a server for first. The app's other
/// connections to the same server ask in this order too, so they mostly check
/// it by the same key.
const PREFERRED: [&str; 2] = ["ssh-ed25519", "ecdsa-"];

/// The plain keys `copy` pins under exactly `name`, each once, the preferred
/// types first. They can be several machines' keys: an address that changed
/// hands leaves both filed under it.
///
/// Only lines as [`pinned_copy`] writes them count. A hashed name, a pattern
/// or a certificate authority also vouches for a server in a copy somebody
/// made by hand, and names no key to hold a connection to. A key the copy
/// revokes under any name is left out.
pub fn keys_under(copy: &[u8], name: &str) -> Vec<PinnedKey> {
    let copy = String::from_utf8_lossy(copy);
    let lines = || copy.lines().map(|line| line.split_whitespace());
    let revoked: Vec<&str> = lines()
        .filter_map(|mut words| (words.next() == Some("@revoked")).then(|| words.nth(2))?)
        .collect();
    let mut keys: Vec<PinnedKey> = Vec::new();
    for mut words in lines() {
        let (Some(names), Some(key_type), Some(blob)) = (words.next(), words.next(), words.next())
        else {
            continue;
        };
        let here = names
            .split(',')
            .any(|listed| listed.eq_ignore_ascii_case(name));
        if here && !revoked.contains(&blob) && keys.iter().all(|key| key.blob != blob) {
            keys.push(PinnedKey {
                key_type: key_type.to_owned(),
                blob: blob.to_owned(),
            });
        }
    }
    keys.sort_by_key(|key| {
        PREFERRED
            .iter()
            .position(|prefix| key.key_type.starts_with(prefix))
            .unwrap_or(PREFERRED.len())
    });
    keys
}

/// Every key a server could prove to a connection that trusts `copy` alone
/// and dials the known_hosts name `name`: [`keys_under`] it, where those are
/// all the copy can let in. None where any other line stands in it, such as
/// one under another name, which `ssh` also looks under without the port.
/// None either where it pins two keys of one type, which one machine doesn't
/// have: several share that name.
pub fn every_key_under(copy: &[u8], name: &str) -> Vec<PinnedKey> {
    let keys = keys_under(copy, name);
    let names_one = |line: &str| {
        let mut words = line.split_whitespace();
        let (filed_under, key_type, blob) = (words.next(), words.next(), words.next());
        filed_under == Some(name)
            && keys.iter().any(|key| {
                key_type == Some(key.key_type.as_str()) && blob == Some(key.blob.as_str())
            })
    };
    let only_those = std::str::from_utf8(copy).is_ok_and(|copy| {
        copy.lines()
            .map(str::trim)
            .all(|line| line.is_empty() || line.starts_with('#') || names_one(line))
    });
    let types: BTreeSet<&str> = keys.iter().map(|key| key.key_type.as_str()).collect();
    if only_those && types.len() == keys.len() {
        keys
    } else {
        Vec::new()
    }
}

/// Whether `copy` pins anything a connection could trust: a line other than
/// a blank one, a comment, or a key marked `@revoked`.
pub fn pins_a_key(copy: &[u8]) -> bool {
    String::from_utf8_lossy(copy).lines().any(|line| {
        let line = line.trim();
        !line.is_empty()
            && !line.starts_with('#')
            && line.split_whitespace().next() != Some("@revoked")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn shared() -> Value {
        serde_json::from_str(include_str!("../testdata/profile-pins.json")).unwrap()
    }

    #[test]
    fn a_copy_holds_the_bytes_the_shared_vectors_name() {
        for case in shared()["copies"].as_array().unwrap() {
            let keys = case["keys"].as_array().unwrap();
            let port = u16::try_from(case["port"].as_u64().unwrap()).unwrap();
            let copy = pinned_copy(
                &crate::ssh_route::profile_known_hosts_name(case["host"].as_str().unwrap(), port),
                keys.iter().map(|key| {
                    (
                        key["keyType"].as_str().unwrap(),
                        key["blob"].as_str().unwrap(),
                    )
                }),
            );
            assert_eq!(copy, case["copy"].as_str().unwrap(), "{case}");
        }
    }

    /// Every copy Dure writes for one machine names its keys. One line it
    /// wouldn't write, and the copy names none: what `ssh` would accept is no
    /// longer known. Nor does it with two keys of one type, as a pool of
    /// machines under one name has.
    #[test]
    fn only_a_copy_as_dure_writes_it_names_every_key() {
        for case in shared()["copies"].as_array().unwrap() {
            let port = u16::try_from(case["port"].as_u64().unwrap()).unwrap();
            let name =
                crate::ssh_route::profile_known_hosts_name(case["host"].as_str().unwrap(), port);
            let copy = case["copy"].as_str().unwrap();
            let pinned = keys_under(copy.as_bytes(), &name);
            let keys = case["keys"].as_array().unwrap();
            assert_eq!(pinned.len(), keys.len(), "{case}");
            for key in keys {
                assert!(pinned.iter().any(|pin| pin.blob == key["blob"]), "{case}");
            }
            let types: BTreeSet<&str> = pinned.iter().map(|key| key.key_type.as_str()).collect();
            if types.len() < pinned.len() {
                assert_eq!(every_key_under(copy.as_bytes(), &name), [], "{case}");
                continue;
            }
            // The same key once more, and one of another type.
            let more = format!("{copy}{copy}{name} ecdsa-sha2-nistp256 AAAAother\n");
            assert_eq!(
                every_key_under(more.as_bytes(), &name).len(),
                pinned.len() + 1
            );
            let taken = format!("# Dure stopped trusting ssh-ed25519 SHA256:x\n\n{copy}");
            for as_written in [copy, &taken] {
                let every = every_key_under(as_written.as_bytes(), &name);
                assert_eq!(every, pinned, "{case}");
            }
            for other in [
                "@cert-authority * ssh-ed25519 AAAA",
                "@revoked db.example ssh-ed25519 AAAA",
                "|1|c2FsdA==|aGFzaA== ssh-ed25519 AAAA",
                "*.example ssh-ed25519 AAAA",
                "db.example,10.0.0.5 ssh-ed25519 AAAA",
                "another.example ssh-ed25519 AAAA",
                "not-a-line",
            ] {
                let mixed = format!("{copy}{other}\n");
                assert_eq!(every_key_under(mixed.as_bytes(), &name), [], "{mixed}");
            }
            assert_eq!(every_key_under(copy.as_bytes(), "elsewhere.example"), []);
        }
        assert_eq!(every_key_under(b"", "db.example"), []);
        let unreadable = b"db.example ssh-ed25519 \xff\n";
        assert_eq!(every_key_under(unreadable, "db.example"), []);
    }

    #[test]
    fn a_copy_pins_a_key_as_the_shared_vectors_say() {
        for case in shared()["pinsAKey"].as_array().unwrap() {
            assert_eq!(
                pins_a_key(case["copy"].as_str().unwrap().as_bytes()),
                case["pins"].as_bool().unwrap(),
                "{case}"
            );
        }
    }
    fn blobs(copy: &str, name: &str) -> Vec<String> {
        keys_under(copy.as_bytes(), name)
            .into_iter()
            .map(|key| key.blob)
            .collect()
    }

    #[test]
    fn the_keys_under_a_name_are_the_plain_ones_preferred_types_first() {
        let copy = "# a comment\n\
                    [box]:2222 ssh-rsa RSA\n\
                    other,[BOX]:2222 ecdsa-sha2-nistp256 ECDSA\n\
                    [box]:2222 ssh-ed25519 ED a comment\n\
                    [box]:2222 ssh-ed25519 ED\n\
                    box ssh-ed25519 PORTLESS\n\
                    * ssh-ed25519 ANYONE\n\
                    |1|c2FsdA==|aGFzaA== ssh-ed25519 HASHED\n\
                    @cert-authority [box]:2222 ssh-ed25519 AUTHORITY\n\
                    [box]:2222 ssh-ed25519\n";
        assert_eq!(blobs(copy, "[box]:2222"), ["ED", "ECDSA", "RSA"]);
        assert_eq!(blobs(copy, "elsewhere"), Vec::<String>::new());
    }

    /// `ssh` refuses a revoked key, whatever else names it. A connection that
    /// is given this key alone would not know.
    #[test]
    fn a_revoked_key_is_no_key_to_hold_a_connection_to() {
        let copy = "box ssh-ed25519 LOST\nbox ssh-rsa KEPT\n@revoked * ssh-ed25519 LOST\n";
        assert_eq!(blobs(copy, "box"), ["KEPT"]);
    }
}
