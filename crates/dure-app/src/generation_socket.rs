//! The name of the local socket one generation of a backend serves at. An
//! update or a fresh install starts a new generation, which has a socket of
//! its own name, so a client tells them apart; the folder they are in
//! belongs to the account and the Dure home, and stays.

use sha2::{Digest as _, Sha256};

const PREFIX: &str = "cp.";
const SUFFIX: &str = ".sock";
const DIGEST_HEX: usize = 32;

/// The file name of `generation`'s socket.
#[must_use]
pub fn generation_socket_name(generation: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(generation.as_bytes()));
    format!("{PREFIX}{}{SUFFIX}", &digest[..DIGEST_HEX])
}

/// Whether `name` has the form [`generation_socket_name`] gives.
#[must_use]
pub fn is_generation_socket_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|name| name.strip_suffix(SUFFIX))
        .is_some_and(|digest| {
            digest.len() == DIGEST_HEX
                && digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_generations_own_socket_name_has_its_form() {
        let name = generation_socket_name("local-v1-0123456789abcdef");
        assert!(is_generation_socket_name(&name), "{name}");
        assert_ne!(name, generation_socket_name("local-v1-fedcba9876543210"));
        let digest = "0123456789abcdef0123456789abcdef";
        for other in [
            "control-plane.sock".to_owned(),
            "cp..sock".to_owned(),
            format!("cp.{}.sock", &digest[1..]),
            format!("cp.{digest}0.sock"),
            format!("cp.{}.sock", digest.to_uppercase()),
            format!("cp.{digest}.sock.sock"),
            format!("xcp.{digest}.sock"),
            format!("cp.{digest}"),
        ] {
            assert!(!is_generation_socket_name(&other), "{other}");
        }
    }
}
