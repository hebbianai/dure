//! The SSH host keys this machine already trusts.
//!
//! Dure never trusts a host key on first use. A key is trusted when a
//! known_hosts file OpenSSH reads holds it under the name OpenSSH looks it up
//! by: the alias's `HostKeyAlias` or the host name, with the port when it is
//! not 22 (`hmux_ssh_transport::KnownHost`). Every connection, libssh2 or
//! russh, direct or through a route, is pinned to these keys.

use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine;
use hmux_ssh_transport::KnownHost;
#[cfg(not(windows))]
use hmux_ssh_transport::SshEndpoint;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The pins for a Host registered at `host:port`, looked up under the name
/// OpenSSH uses for it, through its SSH config alias when it has one. Only
/// remote Hmux asks, which the Windows build does not have.
#[cfg(not(windows))]
pub(crate) fn host_fingerprints(
    host: &str,
    port: u16,
    ssh_config_alias: Option<&str>,
) -> Result<Vec<String>, String> {
    let endpoint = SshEndpoint {
        host: host.to_string(),
        port,
    };
    super::route::Local::of_user()?.host_fingerprints(&endpoint, ssh_config_alias)
}

/// The SHA-256 pins of the keys known for `known_host` under `home`'s
/// known_hosts files, or why there are none.
pub(crate) fn fingerprints_in(known_host: &KnownHost, home: &Path) -> Result<Vec<String>, String> {
    if known_host.name.is_empty()
        || known_host.port == 0
        || known_host
            .name
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return Err("remote_hmux_target_invalid: host and port are required".into());
    }
    let lookup = known_host.lookup();
    let config = fs::read_to_string(home.join(".ssh").join("config")).ok();
    let mut enrolled = false;
    let mut fingerprints = BTreeSet::new();
    for known_hosts in user_known_hosts_files(home, config.as_deref()) {
        if !known_hosts.is_file() {
            continue;
        }
        let output = Command::new("ssh-keygen")
            .args(["-F", &lookup, "-f"])
            .arg(&known_hosts)
            .output()
            .map_err(|error| {
                format!("remote_hmux_host_untrusted: could not inspect known_hosts: {error}")
            })?;
        if !output.status.success() {
            continue;
        }
        enrolled = true;
        fingerprints.extend(fingerprints_from_known_hosts_search(&output.stdout)?);
    }
    if !enrolled {
        return Err(unenrolled_host_error(known_host));
    }
    if fingerprints.is_empty() {
        return Err(format!(
            "remote_hmux_host_untrusted: {lookup} has no usable known_hosts key"
        ));
    }
    Ok(fingerprints.into_iter().collect())
}

/// The way in is OpenSSH's own prompt, where a person compares the key
/// before accepting it. For an alias that is `ssh <alias>`, which also asks
/// about every jump host on the way.
fn unenrolled_host_error(known_host: &KnownHost) -> String {
    format!(
        "remote_hmux_host_untrusted: {} has no enrolled known_hosts key. \
         Connect once with `{}`, check and accept its host key, then try again",
        known_host.lookup(),
        known_host.enrol
    )
}

/// The known_hosts files OpenSSH trusts on this machine: its defaults plus
/// every `UserKnownHostsFile` the user's ssh config names. A host pinned in a
/// per-host file, such as a local forward with its own `UserKnownHostsFile`,
/// connects strictly with `ssh` and must not read as unenrolled here. Entries
/// are still matched by the exact host and port name, so a file only vouches
/// for the names it pins.
fn user_known_hosts_files(home: &Path, config: Option<&str>) -> Vec<PathBuf> {
    let ssh = home.join(".ssh");
    let mut files = vec![ssh.join("known_hosts"), ssh.join("known_hosts2")];
    for line in config.unwrap_or_default().lines() {
        let line = line.trim();
        let keyword_end = line
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(line.len());
        if !line[..keyword_end].eq_ignore_ascii_case("UserKnownHostsFile") {
            continue;
        }
        let value = line[keyword_end..].trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        for entry in value.split_whitespace() {
            let entry = entry.trim_matches('"');
            if entry.eq_ignore_ascii_case("none") || entry.contains('%') {
                continue;
            }
            let path = match entry.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => PathBuf::from(entry),
            };
            if path.is_absolute() && !files.contains(&path) {
                files.push(path);
            }
        }
    }
    files
}

fn fingerprints_from_known_hosts_search(output: &[u8]) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(output)
        .map_err(|_| "remote_hmux_host_untrusted: known_hosts output is not UTF-8".to_string())?;
    let mut fingerprints = BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let _hosts = fields.next();
        let _algorithm = fields.next();
        let Some(encoded_key) = fields.next() else {
            continue;
        };
        let key = base64::engine::general_purpose::STANDARD
            .decode(encoded_key)
            .map_err(|_| {
                "remote_hmux_host_untrusted: known_hosts contains an invalid public key".to_string()
            })?;
        fingerprints.insert(format!(
            "SHA256:{}",
            STANDARD_NO_PAD.encode(Sha256::digest(key))
        ));
    }
    Ok(fingerprints.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known_host(name: &str, port: u16, enrol: &str) -> KnownHost {
        KnownHost {
            name: name.into(),
            port,
            enrol: enrol.into(),
        }
    }

    #[test]
    fn known_hosts_lookup_includes_files_named_by_ssh_config() {
        let home = Path::new("/home/fixture");
        let config = "Host forward\n    HostName 127.0.0.1\n    UserKnownHostsFile ~/.ssh/known_hosts_forward /etc/ssh/pinned \"~/.ssh/known_hosts\"\nHost other\n  userknownhostsfile=/dev/null\nHost off\n    UserKnownHostsFile none ~/.ssh/%h_hosts\n";
        assert_eq!(
            user_known_hosts_files(home, Some(config)),
            vec![
                home.join(".ssh/known_hosts"),
                home.join(".ssh/known_hosts2"),
                home.join(".ssh/known_hosts_forward"),
                PathBuf::from("/etc/ssh/pinned"),
                PathBuf::from("/dev/null"),
            ]
        );
        assert_eq!(
            user_known_hosts_files(home, None),
            vec![
                home.join(".ssh/known_hosts"),
                home.join(".ssh/known_hosts2")
            ]
        );
    }

    #[test]
    fn known_hosts_search_is_projected_to_deduplicated_sha256_pins() {
        let output = b"\
# Host server.example found: line 1\n\
server.example ssh-ed25519 aGVsbG8=\n\
server.example ssh-ed25519 aGVsbG8=\n\
server.example ssh-rsa d29ybGQ=\n";
        assert_eq!(
            fingerprints_from_known_hosts_search(output).unwrap(),
            vec![
                "SHA256:LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ".to_string(),
                "SHA256:SG6kYiTRu0+2gPNPfJrZao8k7Ii+c+qOWmxlJg6cuKc".to_string(),
            ]
        );
    }

    #[test]
    fn keys_are_found_under_the_name_openssh_looks_them_up_by() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        fs::create_dir_all(&ssh).unwrap();
        fs::write(
            ssh.join("known_hosts"),
            "[db-trust]:2200 ssh-ed25519 aGVsbG8=\n10.0.0.5 ssh-ed25519 d29ybGQ=\n",
        )
        .unwrap();
        let aliased = known_host("db-trust", 2200, "ssh db");
        assert_eq!(
            fingerprints_in(&aliased, home.path()).unwrap(),
            ["SHA256:LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ"]
        );
        // The same machine by its address is a different entry.
        let by_address = known_host("10.0.0.5", 2200, "ssh db");
        assert!(fingerprints_in(&by_address, home.path())
            .unwrap_err()
            .starts_with("remote_hmux_host_untrusted: [10.0.0.5]:2200 has no enrolled"));
    }

    #[test]
    fn an_unenrolled_host_names_the_ssh_command_that_enrols_its_key() {
        assert_eq!(
            unenrolled_host_error(&known_host("example.test", 22, "ssh example.test")),
            "remote_hmux_host_untrusted: example.test has no enrolled known_hosts key. \
             Connect once with `ssh example.test`, check and accept its host key, then try again"
        );
        assert!(
            unenrolled_host_error(&known_host("db-trust", 2200, "ssh db.corp"))
                .starts_with("remote_hmux_host_untrusted: [db-trust]:2200 has no")
                && unenrolled_host_error(&known_host("db-trust", 2200, "ssh db.corp"))
                    .contains("Connect once with `ssh db.corp`")
        );
    }
}
