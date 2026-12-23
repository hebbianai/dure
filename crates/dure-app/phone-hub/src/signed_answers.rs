//! What the desktop app signs when the person says, on its card, whether a
//! phone of a full Host's own hub may answer for them (#3460). The app signs
//! these bytes and the Host's backend checks them, so both have them from here.

use serde::{Deserialize, Serialize};

/// Where the Host keeps the key of the app whose answers count, in its Dure home.
pub const KEY_FILE: &str = "hub-answers-key.json";

/// What [`KEY_FILE`] says: the public key, as lowercase hexadecimal.
#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct KeyFile {
    pub key: String,
}

/// `server_id` is the Host's hub, so no other Host takes the answer, and
/// `at_ms` puts it after the one before.
#[must_use]
pub fn signed_bytes(server_id: &str, device_id: &str, allow: bool, at_ms: u64) -> Vec<u8> {
    let mut bytes = b"dure-phone-answers:1\0".to_vec();
    for text in [server_id, device_id] {
        bytes.extend((text.len() as u64).to_be_bytes());
        bytes.extend(text.as_bytes());
    }
    bytes.push(u8::from(allow));
    bytes.extend(at_ms.to_be_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_part_changes_what_is_signed() {
        let signed = signed_bytes("host", "phone", true, 7);
        for other in [
            signed_bytes("hostp", "hone", true, 7),
            signed_bytes("other", "phone", true, 7),
            signed_bytes("host", "other", true, 7),
            signed_bytes("host", "phone", false, 7),
            signed_bytes("host", "phone", true, 8),
        ] {
            assert_ne!(signed, other);
        }
    }
}
