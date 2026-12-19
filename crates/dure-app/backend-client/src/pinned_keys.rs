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
