//! Local release evidence for observed merges. A containing release stays
//! true. A negative answer lasts only while the release refs are unchanged.
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use sha2::{Digest, Sha256};

#[cfg(test)]
tokio::task_local! {
    pub(crate) static CONTAINS_CALLS: std::cell::Cell<usize>;
}

const MAX_MERGES: usize = 1024;
type TagSet = [u8; 32];

#[derive(Clone, Debug)]
enum Evidence {
    Released(String),
    Absent(TagSet),
}

#[derive(Debug)]
struct Entry {
    repository: String,
    commit: String,
    evidence: Evidence,
}

#[derive(Debug, Default)]
pub(crate) struct ReleaseCache(Mutex<VecDeque<Entry>>);

impl ReleaseCache {
    fn get(&self, repository: &str, commit: &str) -> Option<Evidence> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|e| e.repository == repository && e.commit == commit)
            .map(|e| e.evidence.clone())
    }

    fn remember(&self, repository: &str, commit: &str, evidence: Evidence) {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = entries
            .iter_mut()
            .find(|e| e.repository == repository && e.commit == commit)
        {
            if matches!(entry.evidence, Evidence::Absent(_)) {
                entry.evidence = evidence;
            }
            return;
        }
        if entries.len() == MAX_MERGES {
            entries.pop_front();
        }
        entries.push_back(Entry {
            repository: repository.to_owned(),
            commit: commit.to_owned(),
            evidence,
        });
    }
}

/// Shared by all lines of one progress read, including failed ref reads.
pub(crate) struct ReleaseRead<'a> {
    cache: &'a ReleaseCache,
    tags: BTreeMap<String, Option<TagSet>>,
}

impl<'a> ReleaseRead<'a> {
    pub(crate) fn new(cache: &'a ReleaseCache) -> Self {
        Self {
            cache,
            tags: BTreeMap::new(),
        }
    }

    pub(crate) async fn first_containing(
        &mut self,
        repository: &str,
        commit: &str,
    ) -> Option<String> {
        if !Path::new(repository).is_absolute()
            || !matches!(commit.len(), 40 | 64)
            || !commit.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        let cached = self.cache.get(repository, commit);
        if let Some(Evidence::Released(tag)) = cached {
            return Some(tag);
        }
        let tags = match self.tags.get(repository) {
            Some(tags) => *tags,
            None => {
                let tags = release_tags(repository).await;
                self.tags.insert(repository.to_owned(), tags);
                tags
            }
        }?;
        if matches!(cached, Some(Evidence::Absent(old)) if old == tags) {
            return None;
        }

        #[cfg(test)]
        let _ = CONTAINS_CALLS.try_with(|calls| calls.set(calls.get() + 1));
        let names = git(
            repository,
            &[
                "tag",
                "--list",
                "--contains",
                commit,
                "--sort=version:refname",
                "v*",
            ],
        )
        .await?;
        let first = names
            .lines()
            .find(|name| is_release(name))
            .map(str::to_owned);
        let evidence = first
            .clone()
            .map_or(Evidence::Absent(tags), Evidence::Released);
        self.cache.remember(repository, commit, evidence);
        first
    }
}

fn is_release(name: &str) -> bool {
    name.strip_prefix('v')
        .is_some_and(crate::control_plane_build_identity::release_number)
}

// Include object IDs so that moving an existing release tag also invalidates misses.
async fn release_tags(repository: &str) -> Option<TagSet> {
    let refs = git(
        repository,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname:strip=2) %(objectname)",
            "refs/tags/v*",
        ],
    )
    .await?;
    let mut releases = refs
        .lines()
        .filter(|line| {
            line.split_once(' ')
                .is_some_and(|(name, _)| is_release(name))
        })
        .peekable();
    releases.peek()?;
    let mut digest = Sha256::new();
    for line in releases {
        digest.update(line.as_bytes());
        digest.update(b"\n");
    }
    Some(digest.finalize().into())
}

// Missing objects, older Git and inaccessible clones leave the merge as
// the strongest proof. Never fetch an object from a partial clone.
async fn git(repository: &str, args: &[&str]) -> Option<String> {
    let output = crate::workspace_git::process::git_output(
        Path::new(repository),
        ["--git-dir=.", "--no-lazy-fetch", "--no-replace-objects"]
            .into_iter()
            .chain(args.iter().copied()),
        None,
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}
