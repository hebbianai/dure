//! A desktop push review. Only the Git log reader sees identities. Commands
//! return no diagnostics to the caller, including on a failed SSH connection.
use crate::{Budget, GitReader, addresses, forge};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(all(test, unix))]
mod tests;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Push {
    Push,
    ForcePush,
    Sync,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Internal,
    Unknown,
    Public,
}

/// Keep every full ID for the comparison after a person answers.
#[derive(Debug, Serialize)]
pub struct Warning {
    pub visibility: Visibility,
    pub count: usize,
    pub commits: Vec<String>,
}

pub fn local_git(
    root: &Path,
    args: &[&str],
    input: Option<&str>,
    budget: Budget,
) -> Option<String> {
    GitReader::new(root, budget).push_read(args, input)
}

/// A partial rejection can still send other refs. Read only the successful
/// updates in Git's porcelain, grouped by the URL Git actually chose.
pub fn inspect(
    mode: Push,
    mut git: impl FnMut(&[&str], Option<&str>, Budget) -> Option<String>,
    mut gh: impl FnMut(&[&str], Budget) -> Option<String>,
) -> Option<Warning> {
    let budget = addresses::budget();
    let mut args = vec!["push", "--dry-run", "--porcelain", "--no-verify"];
    if matches!(mode, Push::ForcePush) {
        args.push("--force-with-lease");
    }
    let plan = git(&args, None, budget)?;
    let mut commits = Vec::new();
    let mut visibility = Visibility::Internal;
    let mut remotes = None;
    for destination in plan.strip_prefix("To ")?.split("\nTo ") {
        let mut lines = destination.lines();
        let url = lines.next()?;
        if !network(url) {
            continue;
        }
        let updates: Vec<_> = lines
            .filter_map(|line| {
                let mut fields = line.split('\t');
                match fields.next()? {
                    " " | "+" | "*" => fields.next()?.split_once(':'),
                    _ => None,
                }
            })
            .collect();
        if updates.is_empty() {
            continue;
        }
        let urls =
            remotes.get_or_insert_with(|| git(&["remote", "-v"], None, budget).unwrap_or_default());
        let url = ssh_url(url, urls);
        let refs = refresh(url, &mut git, budget);
        let mut exclusions = String::new();
        for oid in refs.values() {
            exclusions.push('^');
            exclusions.push_str(oid);
            exclusions.push('\n');
        }
        let mut found = Vec::new();
        for (source, target) in updates {
            // Revisions travel on stdin, even for a repository with thousands of heads.
            let input = format!("{source}\n{exclusions}");
            let mut history = Vec::new();
            for name in ["HEAD", target] {
                if let Some(oid) = refs.get(name) {
                    history.push(oid.as_str());
                }
            }
            let ids = addresses::exposed(
                |args| {
                    git(
                        args,
                        args.contains(&"--stdin").then_some(input.as_str()),
                        budget,
                    )
                },
                &["--stdin"],
                &history,
                &HashSet::new(),
            );
            if let Some(ids) = ids {
                found.extend(ids);
            }
        }
        if found.is_empty() {
            continue;
        }
        let answer = forge::github_repository(url)
            .and_then(|name| {
                gh(
                    &forge::repository_arguments(&format!("repos/{name}")),
                    Budget::new(Duration::from_secs(10), 4096),
                )
            })
            .unwrap_or_default();
        let audience = match answer.trim_end().split('\t').next() {
            Some("private") => continue,
            Some("internal") => Visibility::Internal,
            Some("public") => Visibility::Public,
            _ => Visibility::Unknown,
        };
        visibility = visibility.max(audience);
        commits.extend(found);
    }
    let mut seen = HashSet::new();
    commits.retain(|id| seen.insert(id.clone()));
    (!commits.is_empty()).then_some(Warning {
        visibility,
        count: commits.len(),
        commits,
    })
}

// Porcelain strips the SSH login, including the "git" in a GitHub URL.
// Recover it only from a matching push URL. Never put HTTP credentials back.
fn ssh_url<'a>(shown: &'a str, remotes: &'a str) -> &'a str {
    let address = shown.strip_prefix("ssh://").unwrap_or(shown);
    if address.contains("://") {
        return shown;
    }
    let mut matches = remotes.lines().filter_map(|line| {
        let (_, url) = line.strip_suffix(" (push)")?.split_once('\t')?;
        let raw = url.strip_prefix("ssh://").unwrap_or(url);
        if raw.contains("://") || shown.starts_with("ssh://") != url.starts_with("ssh://") {
            return None;
        }
        let (login, host) = raw.split_once('@')?;
        (host == address && !login.contains([':', '/'])).then_some(url)
    });
    let Some(first) = matches.next() else {
        return shown;
    };
    if matches.all(|other| other == first) {
        first
    } else {
        shown
    }
}

// Git treats a colon before the first slash as scp syntax, except for
// Windows drive letters. file:// and ordinary paths never publish.
fn network(url: &str) -> bool {
    url.split_once(':').is_some_and(|(host, rest)| {
        !host.contains('/') && host != "file" && !(host.len() == 1 && rest.starts_with(['/', '\\']))
    })
}

fn oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Ask for today's tips, not remote-tracking refs (which may even describe a
/// different repository). Fetch objects only when this clone lacks a tip.
fn refresh(
    url: &str,
    git: &mut impl FnMut(&[&str], Option<&str>, Budget) -> Option<String>,
    budget: Budget,
) -> HashMap<String, String> {
    let advertised = git(
        &[
            "ls-remote",
            "--",
            url,
            "HEAD",
            "refs/heads/*",
            "refs/tags/*",
        ],
        None,
        budget,
    )
    .unwrap_or_default();
    let mut refs: HashMap<_, _> = advertised
        .lines()
        .filter_map(|line| {
            let (id, name) = line.split_once('\t')?;
            oid(id).then(|| (name.to_owned(), id.to_owned()))
        })
        .collect();
    if refs.is_empty() {
        return refs;
    }
    let mut tips = String::new();
    for id in refs.values() {
        tips.push_str(id);
        tips.push('\n');
    }
    let objects = git(
        &["cat-file", "--batch-check=%(objectname)"],
        Some(&tips),
        budget,
    )
    .unwrap_or_default();
    let missing: HashSet<_> = objects
        .lines()
        .filter_map(|line| line.strip_suffix(" missing"))
        .filter(|id| oid(id))
        .collect();
    if !missing.is_empty() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let mut fetch = String::new();
        let mut remove = String::new();
        for id in &missing {
            let name = format!("refs/dure/push/{}-{stamp}/{id}", std::process::id());
            fetch.push_str(&format!("{id}:{name}\n"));
            remove.push_str(&format!("delete {name} {id}\n"));
        }
        let fetched = git(
            &[
                "fetch",
                "--stdin",
                "--atomic",
                "--no-tags",
                "--no-write-fetch-head",
                "--no-prune",
                "--no-recurse-submodules",
                "--no-auto-maintenance",
                "--refmap=",
                "--",
                url,
            ],
            Some(&fetch),
            budget,
        );
        // Clean up even if the fetch spent the entire review budget.
        git(
            &["update-ref", "--stdin"],
            Some(&remove),
            addresses::budget(),
        );
        if fetched.is_none() {
            refs.retain(|_, id| !missing.contains(id.as_str()));
        }
    }
    refs
}
