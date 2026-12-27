//! Local remote selection for an observer request, before any credential is read.

use std::path::Path;

use crate::{Budget, GitReader, ReadFailure};

use super::ForgeUnavailable;

/// Resolve the remote host once, so credential lookup and the API request
/// cannot select different hosts. Reads only local Git configuration.
pub fn repository_host(directory: &Path, budget: Budget) -> Result<String, ForgeUnavailable> {
    let git = GitReader::new(directory, budget);
    let failure = |error| match error {
        ReadFailure::TimedOut => ForgeUnavailable::TimedOut,
        _ => ForgeUnavailable::NotHosted,
    };
    let remotes = git.read(&["remote", "-v"]).map_err(failure)?;
    let resolutions = git
        .read_differences(&["config", "--get-regexp", "^remote\\..*\\.gh-resolved$"])
        .map_err(failure)?;
    let preferred = resolutions.lines().find_map(|line| {
        let (key, _) = line.split_once(' ')?;
        key.strip_prefix("remote.")?.strip_suffix(".gh-resolved")
    });
    let requested = std::env::var("GH_HOST")
        .ok()
        .filter(|host| !host.is_empty());
    let mut candidates: Vec<_> = remotes
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?;
            let host = remote_host(fields.next()?)?;
            if fields.next()? != "(fetch)"
                || requested
                    .as_ref()
                    .is_some_and(|requested| !requested.eq_ignore_ascii_case(&host))
            {
                return None;
            }
            let priority = if preferred == Some(name) {
                4
            } else {
                match name.to_ascii_lowercase().as_str() {
                    "upstream" => 3,
                    "github" => 2,
                    "origin" => 1,
                    _ => 0,
                }
            };
            Some((priority, host))
        })
        .collect();
    candidates.sort_by_key(|(priority, _)| std::cmp::Reverse(*priority));
    candidates
        .into_iter()
        .next()
        .map(|(_, host)| host)
        .ok_or(ForgeUnavailable::NotHosted)
}

fn remote_host(remote: &str) -> Option<String> {
    let (authority, path, ssh) = if let Some(url) = remote.strip_prefix("https://") {
        let (authority, path) = url.split_once('/')?;
        (authority, path, false)
    } else if let Some(url) = remote.strip_prefix("ssh://") {
        let (authority, path) = url.split_once('/')?;
        (authority, path, true)
    } else {
        let (authority, path) = remote.split_once(':')?;
        if !authority.contains('@') {
            return None;
        }
        (authority, path, true)
    };
    let authority = authority.rsplit('@').next()?;
    let (host, port) = authority
        .split_once(':')
        .map_or((authority, None), |(host, port)| (host, Some(port)));
    if host.is_empty()
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
        || port.is_some_and(|port| port.parse::<u16>().ok().filter(|port| *port != 0).is_none())
    {
        return None;
    }
    let (owner, name) = path.trim_end_matches('/').split_once('/')?;
    if [owner, name.strip_suffix(".git").unwrap_or(name)]
        .iter()
        .any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return None;
    }
    // An SSH transport's port does not name the HTTPS API's port.
    Some(if ssh { host } else { authority }.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_urls_name_the_api_host_without_ssh_transport_ports() {
        for (remote, expected) in [
            ("https://github.com/owner/repo.git", Some("github.com")),
            (
                "https://tenant.ghe.com/owner/repo.git",
                Some("tenant.ghe.com"),
            ),
            (
                "ssh://git@ghe.example:2222/owner/repo.git",
                Some("ghe.example"),
            ),
            ("git@ghe.example:owner/repo", Some("ghe.example")),
            ("git@ghe.example:owner/repo.git", Some("ghe.example")),
            (
                "https://ghe.example:8443/owner/repo.git",
                Some("ghe.example:8443"),
            ),
            ("file:///srv/owner/repo.git", None),
            ("/srv/owner/repo.git", None),
            ("git@host:missing-owner", None),
            ("https://host:bad/owner/repo", None),
        ] {
            assert_eq!(remote_host(remote).as_deref(), expected, "{remote}");
        }
    }

    #[test]
    fn forks_prefer_upstream_and_an_explicit_resolution_takes_precedence() {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .current_dir(root.path())
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        };
        git(&["init", "--bare", "."]);
        git(&["remote", "add", "origin", "git@fork.example:person/app.git"]);
        git(&[
            "remote",
            "add",
            "upstream",
            "https://upstream.example/team/app.git",
        ]);
        let budget = || Budget::new(std::time::Duration::from_secs(10), 64 * 1024);
        assert_eq!(
            repository_host(root.path(), budget()).unwrap(),
            "upstream.example"
        );
        git(&["config", "remote.origin.gh-resolved", "base"]);
        assert_eq!(
            repository_host(root.path(), budget()).unwrap(),
            "fork.example"
        );
    }
}
