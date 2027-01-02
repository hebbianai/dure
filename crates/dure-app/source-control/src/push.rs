//! A desktop push review. Only the Git log reader sees identities. Commands
//! return no diagnostics to the caller, including on a failed SSH connection.
use crate::{Budget, GitReader, addresses, forge};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    #[serde(
        rename = "historyUnchecked",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub history_unchecked: bool,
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
    let deadline = Instant::now() + Duration::from_secs(30);
    // A cold tip probe must leave time for the first log. Give each command
    // a fresh limit within the overall deadline, including the host lookup.
    let mut run = |args: &[&str], input: Option<&str>| {
        let step = addresses::budget();
        let end = match args.first() {
            // Always try to delete our temporary refs, even after a timeout.
            Some(&"update-ref") => Instant::now() + Duration::from_secs(2),
            Some(&"cat-file") => deadline - Duration::from_secs(2),
            _ => deadline,
        };
        let budget = Budget::until(end.min(step.deadline()), step.output_limit());
        if budget.deadline() <= Instant::now() {
            return None;
        }
        git(args, input, budget)
    };
    // Full IDs, because a failed ls-remote leaves only the plan's old..new.
    let mut args = vec![
        "-c",
        "core.abbrev=40",
        "push",
        "--dry-run",
        "--porcelain",
        "--no-verify",
    ];
    if matches!(mode, Push::ForcePush) {
        args.push("--force-with-lease");
    }
    let plan = run(&args, None)?;
    let mut commits = Vec::new();
    let mut history_unchecked = false;
    let mut visibility = Visibility::Internal;
    let mut remotes = None;
    for destination in plan.strip_prefix("To ")?.split("\nTo ") {
        let mut lines = destination.lines();
        let shown = lines.next()?;
        if !network(shown) {
            continue;
        }
        let updates: Vec<_> = lines
            .filter_map(|line| {
                let mut fields = line.split('\t');
                match fields.next()? {
                    " " | "+" | "*" => {
                        let (source, target) = fields.next()?.split_once(':')?;
                        let old = fields.next().and_then(|s| s.split("..").next());
                        Some(Update {
                            source,
                            target,
                            old: old.filter(|id| oid(id)),
                            commits: Vec::new(),
                        })
                    }
                    _ => None,
                }
            })
            .collect();
        if updates.is_empty() {
            continue;
        }
        let urls = remotes.get_or_insert_with(|| run(&["remote", "-v"], None).unwrap_or_default());
        let url = ssh_url(shown, urls);
        let (found, unchecked) = review(url, &same_remotes(shown, urls), updates, &mut run);
        if found.is_empty() {
            continue;
        }
        let answer = forge::github_repository(url)
            .filter(|_| Instant::now() < deadline)
            .and_then(|name| {
                gh(
                    &forge::repository_arguments(&format!("repos/{name}")),
                    Budget::until(deadline.min(Instant::now() + Duration::from_secs(10)), 4096),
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
        history_unchecked |= unchecked;
        commits.extend(found);
    }
    let mut seen = HashSet::new();
    commits.retain(|id| seen.insert(id.clone()));
    (!commits.is_empty()).then_some(Warning {
        visibility,
        count: commits.len(),
        commits,
        history_unchecked,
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

/// Remotes that fetch from the very repository this push goes to. One with
/// another push URL is left out: its branches are another repository's.
fn same_remotes<'a>(shown: &str, remotes: &'a str) -> Vec<&'a str> {
    let named = |kind: &str| -> Vec<&'a str> {
        remotes
            .lines()
            .filter_map(|line| line.strip_suffix(kind)?.split_once('\t'))
            .filter(|(_, url)| without_login(url) == shown)
            .map(|(name, _)| name)
            .collect()
    };
    let pushed = named(" (push)");
    let mut names = named(" (fetch)");
    names.retain(|name| pushed.contains(name));
    names
}

/// A URL as Git's porcelain shows it.
fn without_login(url: &str) -> String {
    let (scheme, rest) = match url.find("://") {
        Some(at) => url.split_at(at + 3),
        None => ("", url),
    };
    match rest.split_once('@') {
        Some((login, host)) if !login.contains('/') => format!("{scheme}{host}"),
        _ => url.to_owned(),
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

/// The remote's current tips and which of them are not in the clone yet.
struct Tips {
    refs: HashMap<String, String>,
    missing: HashSet<String>,
    stale: bool,
}

impl Tips {
    fn read(
        git: &mut impl FnMut(&[&str], Option<&str>) -> Option<String>,
        url: &str,
        remotes: &[&str],
        updates: &[Update<'_>],
    ) -> Self {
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
        );
        let stale = advertised.is_none();
        let refs = match advertised {
            Some(advertised) => advertised
                .lines()
                .filter_map(|line| {
                    let (id, name) = line.split_once('\t')?;
                    oid(id).then(|| (name.to_owned(), id.to_owned()))
                })
                .collect(),
            None => Self::last_known(git, remotes, updates),
        };
        let mut missing: HashSet<_> = refs.values().cloned().collect();
        if !missing.is_empty() {
            let mut tips = String::new();
            for id in &missing {
                tips.push_str(id);
                tips.push('\n');
            }
            if let Some(objects) = git(&["cat-file", "--batch-check=%(objectname)"], Some(&tips)) {
                for id in objects.lines() {
                    missing.remove(id);
                }
            }
        }
        Self {
            refs,
            missing,
            stale,
        }
    }

    /// A failure is not an empty repository. What this clone last saw there,
    /// and the tips the dry run named, were published there.
    fn last_known(
        git: &mut impl FnMut(&[&str], Option<&str>) -> Option<String>,
        remotes: &[&str],
        updates: &[Update<'_>],
    ) -> HashMap<String, String> {
        let mut refs = HashMap::new();
        for remote in remotes {
            let prefix = format!("refs/remotes/{remote}/");
            let seen = git(
                &[
                    "for-each-ref",
                    "--format=%(objectname)%09%(refname)",
                    &prefix,
                ],
                None,
            )
            .unwrap_or_default();
            for line in seen.lines() {
                let Some((id, name)) = line.split_once('\t') else {
                    continue;
                };
                let Some(name) = name.strip_prefix(&prefix).filter(|_| oid(id)) else {
                    continue;
                };
                let name = if name == "HEAD" {
                    name.to_owned()
                } else {
                    format!("refs/heads/{name}")
                };
                refs.insert(name, id.to_owned());
            }
        }
        for update in updates {
            if let Some(old) = update.old {
                refs.insert(update.target.to_owned(), old.to_owned());
            }
        }
        refs
    }

    fn here(&self, name: &str) -> Option<&str> {
        self.refs
            .get(name)
            .filter(|id| !self.missing.contains(*id))
            .map(String::as_str)
    }
}

struct Update<'a> {
    source: &'a str,
    target: &'a str,
    /// The receiving branch's tip before this push.
    old: Option<&'a str>,
    commits: Vec<String>,
}

/// Each successful look can discard clean updates. A failed read only adds
/// evidence, so one slow ref cannot hide an earlier finding on another.
fn review(
    url: &str,
    remotes: &[&str],
    mut updates: Vec<Update<'_>>,
    git: &mut impl FnMut(&[&str], Option<&str>) -> Option<String>,
) -> (Vec<String>, bool) {
    let mut tips = Tips::read(git, url, remotes, &updates);
    let mut history_unchecked;
    loop {
        history_unchecked = tips.stale;
        let mut exclusions = String::new();
        for id in tips.refs.values().filter(|id| !tips.missing.contains(*id)) {
            exclusions.push('^');
            exclusions.push_str(id);
            exclusions.push('\n');
        }
        for update in &mut updates {
            let input = format!("{}\n{exclusions}", update.source);
            let history: Vec<_> = ["HEAD", update.target]
                .into_iter()
                .filter_map(|name| tips.here(name))
                .collect();
            let mut failed = false;
            let ids = addresses::exposed(
                |args| {
                    let result = git(args, args.contains(&"--stdin").then_some(input.as_str()));
                    failed |= result.is_none();
                    result
                },
                &["--stdin"],
                &history,
                &HashSet::new(),
            );
            if let Some(ids) = ids {
                if failed {
                    update.commits.extend(ids);
                } else {
                    update.commits = ids;
                }
            }
            // A later successful read replaces both the warning and its reason.
            if !update.commits.is_empty() {
                history_unchecked |= failed
                    || ["HEAD", update.target]
                        .iter()
                        .any(|name| tips.refs.contains_key(*name) && tips.here(name).is_none());
            }
        }
        updates.retain(|update| !update.commits.is_empty());
        if updates.is_empty() || tips.missing.is_empty() {
            break;
        }

        // Fetch address history first. Only a remaining finding justifies
        // fetching other refs to check whether the commit itself is there.
        let mut next: HashSet<_> = updates
            .iter()
            .flat_map(|update| ["HEAD", update.target])
            .filter_map(|name| tips.refs.get(name))
            .filter_map(|id| tips.missing.take(id))
            .collect();
        if next.is_empty() {
            next = std::mem::take(&mut tips.missing);
        }
        if !refresh(url, &next, git) {
            break;
        }
    }
    let commits = updates
        .into_iter()
        .flat_map(|update| update.commits)
        .collect();
    (commits, history_unchecked)
}

fn refresh(
    url: &str,
    missing: &HashSet<String>,
    git: &mut impl FnMut(&[&str], Option<&str>) -> Option<String>,
) -> bool {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut fetch = String::new();
    let mut remove = String::new();
    for id in missing {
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
    );
    // Clean up even if the fetch spent the entire review budget.
    git(&["update-ref", "--stdin"], Some(&remove));
    fetched.is_some()
}
