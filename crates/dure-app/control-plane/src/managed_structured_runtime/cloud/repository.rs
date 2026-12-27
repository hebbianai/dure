//! Whether a push to the project's repository publishes the work.
use super::github_repository;
use dure_source_control::{Budget, GitReader, forge::Forge};
use std::{path::Path, time::Duration};

/// Where `origin` is, as far as Dure can tell.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Repository {
    /// On GitHub, and only the people it was shared with see it.
    Private(String),
    /// Public, open to a whole company, or not readable from here.
    Other(Option<String>),
}

pub(crate) async fn read(directory: &Path, forge: &Forge) -> Repository {
    let budget = || Budget::new(Duration::from_secs(10), 4096);
    let cwd = directory.to_owned();
    let origin = tokio::task::spawn_blocking(move || {
        GitReader::new(&cwd, budget()).read(&["remote", "get-url", "--all", "origin"])
    })
    .await;
    let Ok(Ok(origin)) = origin else {
        return Repository::Other(None);
    };
    let Some(name) = github_repository(origin.trim()) else {
        return Repository::Other(None);
    };
    let path = format!("repos/{name}");
    let arguments = [
        "api",
        "--hostname",
        "github.com",
        &path,
        "--jq",
        ".visibility",
    ];
    let seen = forge
        .run_async(directory, &arguments, budget(), tokio::time::sleep)
        .await;
    match seen {
        Ok(visibility) if visibility.trim() == "private" => Repository::Private(name.into()),
        _ => Repository::Other(Some(name.into())),
    }
}
