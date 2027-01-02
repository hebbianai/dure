//! Who sees a push to the project's repository.
use super::github_repository;
use dure_app::AgentCloudRepositoryV1::{self, Internal, Private, Public, Unknown};
use dure_source_control::{Budget, GitReader, forge::Forge};
use std::{path::Path, time::Duration};

/// `origin`, as far as Dure can tell from here.
pub struct Repository {
    /// Its name on GitHub.
    pub name: Option<String>,
    pub seen_by: AgentCloudRepositoryV1,
    pub account: Option<PushAccount>,
}

pub enum Purpose {
    Launch,
    Visibility,
}

/// Only a validated no-reply identity may enter the prompt.
pub struct PushAccount(String);

impl PushAccount {
    fn from_user(user: &str) -> Option<Self> {
        let (id, login) = user.trim_end_matches(['\r', '\n']).split_once('\t')?;
        if id.starts_with('0')
            || !id.bytes().all(|b| b.is_ascii_digit())
            || id.parse::<u64>().is_err()
            || login.len() > 39
            || !login
                .split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return None;
        }
        Some(Self(format!("{id}+{login}@users.noreply.github.com")))
    }

    pub(super) fn address(&self) -> &str {
        &self.0
    }
}

fn budget() -> Budget {
    Budget::new(Duration::from_secs(10), 4096)
}

pub async fn read(directory: &Path, forge: &Forge, purpose: Purpose) -> Repository {
    let cwd = directory.to_owned();
    let origin = tokio::task::spawn_blocking(move || {
        GitReader::new(&cwd, budget()).read(&["remote", "get-url", "--all", "origin"])
    })
    .await;
    let name = match &origin {
        Ok(Ok(origin)) => github_repository(origin.trim()).map(str::to_owned),
        _ => None,
    };
    let Some(name) = name else {
        return Repository {
            name,
            seen_by: Unknown,
            account: None,
        };
    };
    named(directory, forge, name, purpose).await
}

/// The repository `name` on GitHub.
pub(crate) async fn named(
    directory: &Path,
    forge: &Forge,
    name: String,
    purpose: Purpose,
) -> Repository {
    // Share the deadline so looking up an account can't double the launch delay.
    let budget = budget();
    let path = format!("repos/{name}");
    let arguments = [
        "api",
        "--hostname",
        "github.com",
        &path,
        "--jq",
        "[.visibility, .permissions.push] | @tsv",
    ];
    let answer = forge
        .run_async(directory, &arguments, budget, tokio::time::sleep)
        .await
        .unwrap_or_default();
    let answer = answer.trim_end_matches(['\r', '\n']);
    let (visibility, permission) = answer.split_once('\t').unwrap_or((answer, ""));
    let seen_by = match visibility {
        "private" => Private,
        "internal" => Internal,
        "public" => Public,
        _ => Unknown,
    };
    let account =
        if matches!(purpose, Purpose::Launch) && seen_by != Private && permission == "true" {
            let user = [
                "api",
                "--hostname",
                "github.com",
                "user",
                "--jq",
                "[.id, .login] | @tsv",
            ];
            forge
                .run_async(directory, &user, budget, tokio::time::sleep)
                .await
                .ok()
                .and_then(|user| PushAccount::from_user(&user))
        } else {
            None
        };
    Repository {
        name: Some(name),
        seen_by,
        account,
    }
}
