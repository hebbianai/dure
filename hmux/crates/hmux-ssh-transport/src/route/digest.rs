//! How an SSH config alias reaches its machine, as a Host saves it.
//!
//! The same address and known_hosts name can stand for another machine when
//! the alias reaches it through another jump host, or checks its key in other
//! known_hosts files. A Host is saved with both facts, as digests: a
//! `ProxyCommand` can hold secrets, and only equality matters. The value stays
//! on this computer.

use super::resolve::{Proxy, Resolution};
use sha2::{Digest, Sha256};
use std::fmt;
use std::path::PathBuf;

/// How many bytes of each SHA-256 are kept.
const KEPT_BYTES: usize = 16;

/// Digests of the route `ssh -G` prints for an alias (its `ProxyJump` or
/// `ProxyCommand`, or none) and of the known_hosts files it checks the
/// machine's key in. Its text, `<route>.<files>` in lower-case hex, is what a
/// Host is saved with.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RouteDigest {
    route: String,
    files: String,
}

impl RouteDigest {
    pub(super) fn of(resolution: &Resolution) -> Self {
        let route = match &resolution.proxy {
            None => "none".to_string(),
            Some(Proxy::Jump(hops)) => format!("proxyjump {hops}"),
            Some(Proxy::Command(command)) => format!("proxycommand {command}"),
        };
        let files = |files: &[PathBuf]| {
            files
                .iter()
                .map(|file| file.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\0")
        };
        let files = format!(
            "{}\n{}",
            files(&resolution.user_known_hosts),
            files(&resolution.global_known_hosts)
        );
        Self {
            route: digest("route", &route),
            files: digest("known_hosts files", &files),
        }
    }

    /// The digest a Host was saved with, `None` for text this client never
    /// writes.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (route, files) = text.split_once('.')?;
        let is_part = |part: &str| {
            part.len() == KEPT_BYTES * 2
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        (is_part(route) && is_part(files)).then(|| Self {
            route: route.to_string(),
            files: files.to_string(),
        })
    }

    /// Whether the alias goes through the route the Host `saved` with.
    pub(super) fn takes_route_of(&self, saved: &Self) -> bool {
        self.route == saved.route
    }

    /// Whether the alias checks its key in the files the Host `saved` with.
    pub(super) fn reads_files_of(&self, saved: &Self) -> bool {
        self.files == saved.files
    }
}

impl fmt::Display for RouteDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.route, self.files)
    }
}

/// SHA-256 of `text` under the name of what it is, cut to [`KEPT_BYTES`].
fn digest(what: &str, text: &str) -> String {
    let digest = Sha256::new()
        .chain_update(b"dure ssh config alias ")
        .chain_update(what.as_bytes())
        .chain_update(b"\n")
        .chain_update(text.as_bytes())
        .finalize();
    digest[..KEPT_BYTES]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOLVED: &str = "user ops\nhostname 10.0.0.5\nport 22\n\
                            userknownhostsfile /home/me/.ssh/known_hosts\n\
                            globalknownhostsfile /etc/ssh/ssh_known_hosts\n";

    fn of(extra: &str) -> RouteDigest {
        RouteDigest::of(&super::super::resolve::read(&format!("{RESOLVED}{extra}")).unwrap())
    }

    #[test]
    fn tells_another_jump_host_and_other_trust_files_apart() {
        let direct = of("");
        let site_a = of("proxyjump site-a\n");
        let site_b = of("proxyjump site-b\n");
        let command = of("proxycommand nc site-a 22\n");
        for other in [&site_a, &site_b, &command] {
            assert!(!other.takes_route_of(&direct));
            assert!(other.reads_files_of(&direct));
        }
        assert!(!site_b.takes_route_of(&site_a));
        assert!(of("proxyjump site-a\n").takes_route_of(&site_a));

        let per_site = of("userknownhostsfile /home/me/.ssh/known_hosts_site_b\n");
        assert!(per_site.takes_route_of(&direct));
        assert!(!per_site.reads_files_of(&direct));
        let global = of("globalknownhostsfile /etc/ssh/site_b\n");
        assert!(!global.reads_files_of(&direct));
    }

    /// A `ProxyCommand` can hold a secret, so only digests are kept.
    #[test]
    fn keeps_no_part_of_the_route_it_digests() {
        let saved = of("proxycommand sshpass -p hunter2 ssh -W %h:%p gate\n").to_string();
        assert!(
            !saved.contains("hunter2") && !saved.contains("gate"),
            "{saved}"
        );
        assert_eq!(saved.len(), KEPT_BYTES * 4 + 1, "{saved}");
    }

    #[test]
    fn reads_back_only_the_text_it_writes() {
        let saved = of("proxyjump site-a\n");
        assert_eq!(RouteDigest::parse(&saved.to_string()), Some(saved.clone()));
        let text = saved.to_string();
        for written in [
            "",
            "none",
            &text.to_uppercase(),
            &text.replace('.', ""),
            &format!("{text}."),
            &text[1..],
        ] {
            assert_eq!(RouteDigest::parse(written), None, "{written:?}");
        }
    }
}
