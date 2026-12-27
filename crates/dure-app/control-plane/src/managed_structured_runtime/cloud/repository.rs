//! Who sees a push to the project's repository.
use super::github_repository;
use dure_app::AgentCloudRepositoryV1::{self, Internal, Private, Public, Unknown};
use dure_source_control::{Budget, GitReader, forge::Forge};
use std::{path::Path, time::Duration};

/// `origin`, as far as Dure can tell from here.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Repository {
    /// Its name on GitHub.
    pub(crate) name: Option<String>,
    pub(crate) seen_by: AgentCloudRepositoryV1,
}

fn budget() -> Budget {
    Budget::new(Duration::from_secs(10), 4096)
}

pub(crate) async fn read(directory: &Path, forge: &Forge) -> Repository {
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
        };
    };
    named(directory, forge, name).await
}

/// The repository `name` on GitHub.
pub(crate) async fn named(directory: &Path, forge: &Forge, name: String) -> Repository {
    let path = format!("repos/{name}");
    let arguments = [
        "api",
        "--hostname",
        "github.com",
        &path,
        "--jq",
        ".visibility",
    ];
    let visibility = forge
        .run_async(directory, &arguments, budget(), tokio::time::sleep)
        .await;
    let seen_by = match visibility.as_deref().map(str::trim) {
        Ok("private") => Private,
        Ok("internal") => Internal,
        Ok("public") => Public,
        _ => Unknown,
    };
    Repository {
        name: Some(name),
        seen_by,
    }
}
