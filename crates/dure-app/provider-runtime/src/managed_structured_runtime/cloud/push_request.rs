//! What Dure asks a cloud agent to do with its changes, the same for every
//! provider. What each has to say after a push is its own.
use super::repository::{PushAccount, Repository};
use dure_app::{AgentCloudPushRequestV1, AgentCloudRepositoryV1::Private};

pub struct PushRequest {
    /// The repository's changes are to be pushed unless the user says not to.
    pub by_default: bool,
    pub text: String,
    /// What the conversation says that Dure added.
    pub added: AgentCloudPushRequestV1,
}

/// A push to a repository that others see publishes the work and can't be
/// taken back, so only a private one is asked for by default, and one that the
/// person `allowed`.
pub fn push_request(
    branch: &str,
    repository: &Repository,
    allowed: bool,
    provider: &dure_app::ProviderIdV1,
) -> PushRequest {
    let by_default = allowed || repository.seen_by == Private;
    let place = match &repository.name {
        Some(name) => format!("of {name}"),
        None => "on origin".into(),
    };
    let mut text = if by_default {
        format!(
            "Whenever you change files of the repository in this conversation, and unless the user says not to publish them: commit them and push the commit to the branch {branch} {place}. Push to no other branch, never force a push, and open a pull request only if the user asks for one."
        )
    } else {
        format!(
            "Only publish what the user asks for. If the user asks you to push your changes, use the branch {branch} {place}, and never force a push."
        )
    };
    if repository.seen_by != Private {
        let fallback = match provider.as_str() {
            "claude" => "noreply@anthropic.com",
            _ => "noreply@openai.com",
        };
        let address = repository
            .account
            .as_ref()
            .map_or(fallback, PushAccount::address);
        text.push_str(&format!(
            " Commit as {address}. Use no person's email address in the author, committer or trailers. Before pushing, check every new commit with `git log --format=fuller` and correct any mistakes first."
        ));
    }
    PushRequest {
        by_default,
        text,
        added: AgentCloudPushRequestV1 {
            branch: branch.to_owned(),
            repository: repository.seen_by,
            allowed,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;
    use crate::managed_structured_runtime::cloud::repository::{Purpose, named};
    use dure_source_control::forge::Forge;

    #[tokio::test]
    async fn only_a_push_account_can_supply_the_address() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("gh");
        let forge = Forge::at(&program);
        let repo = || {
            named(
                dir.path(),
                &forge,
                "example/project".into(),
                Purpose::Launch,
            )
        };
        let codex = dure_app::ProviderIdV1::new("codex").unwrap();
        let missing = repo().await;
        assert!(
            push_request("codex/task", &missing, false, &codex)
                .text
                .contains("noreply@openai.com")
        );
        let claude = dure_app::ProviderIdV1::new("claude").unwrap();
        assert!(
            push_request("claude/task", &missing, false, &claude)
                .text
                .contains("noreply@anthropic.com")
        );
        for visibility in ["private", "public", "internal", "unknown"] {
            for push in [true, false] {
                for account in [
                    "42\\tWork-User",
                    "0\\tUser",
                    "bad\\tUser",
                    "42\\tbad--name",
                    "42\\tbad name",
                ] {
                    write_fixture_executable(
                        &program,
                        format!(
                            r#"#!/bin/sh
case "$*" in
"api --hostname github.com repos/example/project "*) printf '{visibility}\t{push}\n' ;;
"api --hostname github.com user "*) echo read >> users; printf '{account}\n' ;;
*) exit 1 ;;
esac
"#
                        ),
                    );
                    let repository = repo().await;
                    let observed = named(
                        dir.path(),
                        &forge,
                        "example/project".into(),
                        Purpose::Visibility,
                    )
                    .await;
                    assert!(observed.account.is_none());
                    let lookup = visibility != "private" && push;
                    let users = dir.path().join("users");
                    assert_eq!(
                        std::fs::read_to_string(&users)
                            .unwrap_or_default()
                            .lines()
                            .count(),
                        usize::from(lookup)
                    );
                    std::fs::write(users, "").unwrap();
                    for allowed in [false, true] {
                        let words = push_request("codex/task", &repository, allowed, &codex).text;
                        if visibility == "private" {
                            assert_eq!(
                                words,
                                "Whenever you change files of the repository in this conversation, and unless the user says not to publish them: commit them and push the commit to the branch codex/task of example/project. Push to no other branch, never force a push, and open a pull request only if the user asks for one."
                            );
                        } else {
                            let expected = if lookup && account == "42\\tWork-User" {
                                "42+Work-User@users.noreply.github.com"
                            } else {
                                "noreply@openai.com"
                            };
                            assert!(words.contains(&format!("Commit as {expected}.")));
                            assert!(
                                words.contains("author, committer") && words.contains("trailers")
                            );
                            assert!(words.contains("git log"));
                        }
                    }
                }
            }
        }
    }
}
