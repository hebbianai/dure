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
}
