//! What an app SSH Host ID may be, as every Rust reader checks it: the
//! backend host links (`backend-hosts.json`) and the Host a diff review was
//! captured on.

/// A Host ID as the app makes them: one registered from an SSH config alias
/// carries the alias in hex, and aliases run to 512 bytes.
const MAX_APP_SSH_HOST_ID_BYTES: usize = 2048;

/// An app SSH Host ID: letters, digits, `-` and `_`, never starting with
/// `-`, as `isDureSshHostIdV1` in the CLI's protocol identity has it.
#[must_use]
pub fn valid_app_ssh_host_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_APP_SSH_HOST_ID_BYTES
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ssh_host_ids_keep_the_cli_grammar() {
        assert!(valid_app_ssh_host_id("host-a"));
        assert!(valid_app_ssh_host_id("6f1c_9e2a"));
        assert!(valid_app_ssh_host_id(
            &"a".repeat(MAX_APP_SSH_HOST_ID_BYTES)
        ));
        assert!(!valid_app_ssh_host_id(""));
        assert!(!valid_app_ssh_host_id("-host"));
        assert!(!valid_app_ssh_host_id("host a"));
        assert!(!valid_app_ssh_host_id("host.a"));
        assert!(!valid_app_ssh_host_id(
            &"a".repeat(MAX_APP_SSH_HOST_ID_BYTES + 1)
        ));
    }
}
