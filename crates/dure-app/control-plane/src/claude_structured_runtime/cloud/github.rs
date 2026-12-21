//! Pin the origin at launch. Never take a result URL from model output or
//! a branch with the same name in somebody else's fork.
use super::{CommandError, failure};
use dure_source_control::{Budget, GitReader, forge::Forge};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, time::Duration};

fn budget() -> Budget {
    Budget::new(Duration::from_secs(10), 32768)
}

fn repository(origin: &str) -> Option<&str> {
    let name = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| origin.strip_prefix(prefix))?
    .trim_end_matches('/');
    let name = name.strip_suffix(".git").unwrap_or(name);
    valid_name(name).then_some(name)
}

fn valid_name(name: &str) -> bool {
    let Some((owner, repo)) = name.split_once('/') else {
        return false;
    };
    [owner, repo].into_iter().all(|s| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })
}

fn checkout_error() -> CommandError {
    failure("cloud_claude_checkout")
}
fn github_error() -> CommandError {
    failure("cloud_claude_github")
}

fn local(cwd: &Path) -> Result<(String, String), CommandError> {
    let git = GitReader::new(cwd, budget());
    let read = |args: &[&str]| {
        git.read(args)
            .map(|out| out.trim().to_owned())
            .map_err(|_| checkout_error())
    };
    // Full-clone bundles can include every local branch. A clean status
    // on main alone would still let unpublished commits leave this computer.
    if read(&["symbolic-ref", "HEAD"])? != "refs/heads/main"
        || !read(&[
            "rev-list",
            "--max-count=1",
            "--branches",
            "--tags",
            "--not",
            "HEAD",
            "--remotes=origin",
        ])?
        .is_empty()
        || !read(&[
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ])?
        .is_empty()
    {
        return Err(checkout_error());
    }
    let origin = read(&["remote", "get-url", "--all", "origin"])?;
    let slug = repository(&origin).ok_or_else(checkout_error)?;
    let head = read(&["rev-parse", "--verify", "HEAD"])?;
    Ok((slug.to_owned(), head))
}

pub(super) async fn verify(
    cwd: &Path,
    forge: &Forge,
    branch: &str,
) -> Result<String, CommandError> {
    let directory = cwd.to_owned();
    let (repo, head) = tokio::task::spawn_blocking(move || local(&directory))
        .await
        .map_err(|_| checkout_error())??;
    let (main, observed) = read(cwd, forge, &repo, branch).await?;
    if head != main || (branch != "main" && observed.is_some()) {
        return Err(checkout_error());
    }
    Ok(repo)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ResultRef {
    sha: String,
    pub(super) pull: Option<u64>,
}

impl ResultRef {
    pub(super) fn advances(&self, baseline: Option<&Self>) -> bool {
        baseline.is_none_or(|before| {
            self.sha != before.sha || (self.pull.is_some() && self.pull != before.pull)
        })
    }

    pub(super) fn link(&self, repo: &str, branch: &str) -> String {
        match self.pull {
            Some(number) => format!("https://github.com/{repo}/pull/{number}"),
            None => format!("https://github.com/{repo}/tree/{branch}"),
        }
    }
}

const QUERY: &str = "query($owner:String!,$repo:String!,$branch:String!,$head:String!) {
    repository(owner:$owner,name:$repo) {
      nameWithOwner
      main:ref(qualifiedName:\"refs/heads/main\") {target {oid}}
      head:ref(qualifiedName:$head) {target {oid}}
      pullRequests(headRefName:$branch,first:5,orderBy:{field:CREATED_AT,direction:DESC}) {
        nodes {number headRefName headRefOid isCrossRepository}
      }
    }
}";

pub(super) async fn read(
    cwd: &Path,
    forge: &Forge,
    name: &str,
    branch: &str,
) -> Result<(String, Option<ResultRef>), CommandError> {
    if !valid_name(name) {
        return Err(github_error());
    }
    let (owner, repo) = name.split_once('/').ok_or_else(github_error)?;
    let output = forge
        .run_async(
            cwd,
            &[
                "api",
                "graphql",
                "--hostname",
                "github.com",
                "-f",
                &format!("query={QUERY}"),
                "-f",
                &format!("owner={owner}"),
                "-f",
                &format!("repo={repo}"),
                "-f",
                &format!("head=refs/heads/{branch}"),
                "-f",
                &format!("branch={branch}"),
            ],
            budget(),
            tokio::time::sleep,
        )
        .await
        .map_err(|_| github_error())?;
    parse(&output, name, branch)
}

fn sha(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|id| id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn parse(
    output: &str,
    name: &str,
    branch: &str,
) -> Result<(String, Option<ResultRef>), CommandError> {
    let response: Value = serde_json::from_str(output).map_err(|_| github_error())?;
    let repo = &response["data"]["repository"];
    if !response["errors"].is_null()
        || !repo["nameWithOwner"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    {
        return Err(github_error());
    }
    let main = sha(&repo["main"]["target"]["oid"]).ok_or_else(github_error)?;
    let head = match repo.get("head").ok_or_else(github_error)? {
        Value::Null => None,
        value => Some(sha(&value["target"]["oid"]).ok_or_else(github_error)?),
    };
    let pr = repo["pullRequests"]["nodes"]
        .as_array()
        .ok_or_else(github_error)?
        .iter()
        .find_map(|pr| {
            let number = pr["number"].as_u64()?;
            let oid = sha(&pr["headRefOid"])?;
            (number > 0
                && pr["headRefName"] == branch
                && pr["isCrossRepository"] == false
                && head.is_none_or(|current| current == oid))
            .then_some((number, oid))
        });
    let result = head
        .or_else(|| pr.map(|(_, oid)| oid))
        .map(|oid| ResultRef {
            sha: oid.to_owned(),
            pull: pr.map(|(number, _)| number),
        });
    Ok((main.to_owned(), result))
}
