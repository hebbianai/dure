//! Where the observer asks the code host: `gh` in production, a script in
//! tests.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use dure_source_control::Budget;
use dure_source_control::forge::{
    Forge, ForgeRefusal, ForgeUnavailable, HeadPullRequestQuery, HeadPullRequests, repository_host,
};

/// How long one request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// What one answer may print.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

pub(crate) type HeadPullRequestsFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HeadPullRequests, ForgeRefusal>> + Send + 'a>>;

/// Answers a [`HeadPullRequestQuery`] for the repository whose shared Git
/// directory is `repository`.
pub(crate) trait PullRequestForge: Send + Sync {
    fn head_pull_requests<'a>(
        &'a self,
        repository: &'a Path,
        query: &'a HeadPullRequestQuery,
    ) -> HeadPullRequestsFuture<'a>;
}

/// The person's own `gh`, with their sign-in, bounded per request and started
/// at background priority: nobody waits on these answers.
pub(crate) struct GhPullRequestForge {
    forge: Forge,
}

impl GhPullRequestForge {
    pub(crate) fn new(forge: Forge) -> Self {
        Self {
            forge: forge.in_background(),
        }
    }
}

impl PullRequestForge for GhPullRequestForge {
    fn head_pull_requests<'a>(
        &'a self,
        repository: &'a Path,
        query: &'a HeadPullRequestQuery,
    ) -> HeadPullRequestsFuture<'a> {
        Box::pin(async move {
            // Two pages per PR on up to forty followed branches can exceed 1 MiB.
            let limit = if query.has_followers() {
                4 * MAX_ANSWER_BYTES
            } else {
                MAX_ANSWER_BYTES
            };
            let budget = Budget::new(REQUEST_TIMEOUT, limit);
            let directory = repository.to_owned();
            let host = tokio::task::spawn_blocking(move || repository_host(&directory, budget))
                .await
                .map_err(|_| ForgeUnavailable::Failed)??;
            self.forge
                .head_pull_requests_async(repository, &host, query, budget, tokio::time::sleep)
                .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;

    fn fixture_repository(path: &Path, remote: &str) {
        for args in [
            vec!["init", "--bare", "."],
            vec!["remote", "add", "origin", remote],
        ] {
            assert!(
                std::process::Command::new("git")
                    .current_dir(path)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn answers_allow_one_mib_without_followers_and_four_with_followers() {
        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "https://github.com/example/app.git");
        let gh = root.path().join("gh");
        write_fixture_executable(
            &gh,
            "#!/bin/sh\nif [ \"$1\" = auth ]; then echo fixture-token; exit; fi\ncat answer\n",
        );
        let forge = GhPullRequestForge::new(Forge::at(gh));
        let mut query = HeadPullRequestQuery::new(["a"]);
        for mib in [1, 4] {
            if mib == 4 {
                query.follow("a");
            }
            for extra in [0, 1] {
                let mut data =
                    br#"{"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[]}}}}"#
                        .to_vec();
                data.resize(mib * 1024 * 1024 + extra, b' ');
                std::fs::write(root.path().join("answer"), data).unwrap();
                let result = forge.head_pull_requests(root.path(), &query).await;
                assert_eq!(result.is_ok(), extra == 0, "{mib} MiB plus {extra}");
            }
        }
    }

    /// The production adapter runs `gh` in the repository's shared Git
    /// directory with the query's arguments and reads its answer.
    #[tokio::test]
    async fn gh_is_asked_in_the_shared_git_directory_and_its_answer_read() {
        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "https://github.com/example/app.git");
        let repository = root.path().join("app.git");
        std::fs::create_dir(&repository).unwrap();
        let repository = repository.canonicalize().unwrap();
        fixture_repository(&repository, "https://github.com/example/app.git");
        let gh = root.path().join("gh");
        let argv = root.path().join("argv");
        write_fixture_executable(
            &gh,
            format!(
                "#!/bin/sh\nif [ \"$1\" = auth ]; then echo fixture-token; exit; fi\n\
                 [ \"$GH_TOKEN\" = fixture-token ] || exit 1\n\
                 {{ pwd; printf '%s\\n' \"$@\"; }} > '{}'\n\
                 printf 'HTTP/2.0 200 OK\\r\\nX-Ratelimit-Limit: 5000\\r\\n\\r\\n'\n\
                 printf '%s' '{{\"data\":{{\"repository\":{{\"nameWithOwner\":\"example/app\",\"b0\":{{\"nodes\":[]}}}}}}}}'\n",
                argv.display()
            ),
        );
        let query = HeadPullRequestQuery::new(["agent/a"]);

        let answer = GhPullRequestForge::new(Forge::at(&gh))
            .head_pull_requests(&repository, &query)
            .await
            .unwrap();

        assert_eq!(answer.repository, "example/app");
        assert_eq!(answer.branches, [("agent/a".to_owned(), vec![])]);
        let recorded = std::fs::read_to_string(&argv).unwrap();
        assert!(!recorded.contains("fixture-token"));
        assert!(recorded.contains("--include\n--hostname\ngithub.com"));
        let mut lines = recorded.lines();
        assert_eq!(lines.next(), repository.to_str());
        assert_eq!(
            lines.take(8).collect::<Vec<_>>(),
            [
                "api",
                "graphql",
                "-F",
                "owner={owner}",
                "-F",
                "name={repo}",
                "-f",
                "b0=agent/a"
            ]
        );
    }

    #[tokio::test]
    async fn a_nonzero_gh_exit_preserves_lifecycle_data_only_for_rollup_errors() {
        use serde_json::json;
        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "https://github.com/example/app.git");
        let gh = root.path().join("gh");
        let body = root.path().join("body");
        write_fixture_executable(
            &gh,
            "#!/bin/sh\nif [ \"$1\" = auth ]; then echo fixture-token; exit; fi\n\
             printf 'HTTP/2.0 200 OK\\n\\n'\ncat body\necho 'GraphQL: forbidden' >&2\nexit 1\n",
        );
        let forge = GhPullRequestForge::new(Forge::at(gh));
        let query = HeadPullRequestQuery::new(["agent/a"]);
        let ask = || forge.head_pull_requests(root.path(), &query);
        let mut response = json!({
            "data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[
                {"number":13,"state":"OPEN","url":"open","createdAt":"now","headRefOid":"abc","statusCheckRollup":null},
                {"number":12,"state":"MERGED","url":"merged","createdAt":"now","mergedAt":"later"},
                {"number":11,"state":"OPEN","url":"other","createdAt":"now","headRefOid":"def","statusCheckRollup":{"state":"SUCCESS"}}
            ]}}},
            "errors":[
                {"path":["repository","b0","nodes",0,"statusCheckRollup"]},
                {"path":["repository","b0","nodes",1,"statusCheckRollup","state"]}
            ]
        });
        std::fs::write(&body, response.to_string()).unwrap();
        let answer = ask().await.unwrap();
        let pulls = &answer.branches[0].1;
        assert_eq!(pulls[0].state, "OPEN");
        assert!(pulls[0].checks.is_none());
        assert_eq!(pulls[1].merged_at.as_deref(), Some("later"));
        assert_eq!(pulls[2].checks.as_ref().unwrap().state, "SUCCESS");

        response["errors"][1]["path"] = json!(["repository", "b0", "nodes", 1, "mergedAt"]);
        std::fs::write(&body, response.to_string()).unwrap();
        assert_eq!(ask().await, Err(ForgeUnavailable::Failed.into()));
        std::fs::write(&body, json!({"errors":[response["errors"][0]]}).to_string()).unwrap();
        assert_eq!(ask().await, Err(ForgeUnavailable::Failed.into()));
    }

    #[tokio::test]
    async fn a_rate_limited_gh_is_told_apart() {
        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "https://github.com/example/app.git");
        let gh = root.path().join("gh");
        write_fixture_executable(
            &gh,
            "#!/bin/sh\nif [ \"$1\" = auth ]; then echo fixture-token; exit; fi\n\
             printf 'HTTP/2.0 403 Forbidden\\nX-Ratelimit-Limit: 5000\\nX-Ratelimit-Remaining: 0\\nX-Ratelimit-Resource: graphql\\n\\n{}'\n\
             echo 'GraphQL: API rate limit exceeded for user ID 1.' >&2\nexit 1\n",
        );

        assert_eq!(
            GhPullRequestForge::new(Forge::at(&gh))
                .head_pull_requests(root.path(), &HeadPullRequestQuery::new(["agent/a"]))
                .await,
            Err(ForgeRefusal::RateLimited)
        );
    }

    #[tokio::test]
    async fn failed_credential_lookup_never_starts_the_api_request() {
        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "https://github.com/example/app.git");
        let gh = root.path().join("gh");
        let requested = root.path().join("requested");
        write_fixture_executable(
            &gh,
            format!(
                "#!/bin/sh\nif [ \"$1\" = auth ]; then echo fixture-credential-must-not-escape >&2; exit 1; fi\n\
                 touch '{}'\necho 'API rate limit exceeded' >&2\nexit 1\n",
                requested.display()
            ),
        );
        assert_eq!(
            GhPullRequestForge::new(Forge::at(gh))
                .head_pull_requests(root.path(), &HeadPullRequestQuery::new(["agent/a"]))
                .await,
            Err(dure_source_control::forge::ForgeUnavailable::NotAuthenticated.into())
        );
        assert!(!requested.exists());
    }

    #[tokio::test]
    async fn a_timed_out_credential_lookup_never_starts_the_api_request() {
        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "https://github.com/example/app.git");
        let gh = root.path().join("gh");
        let requested = root.path().join("requested");
        write_fixture_executable(
            &gh,
            format!(
                "#!/bin/sh\nif [ \"$1\" = auth ]; then sleep 10; exit; fi\ntouch '{}'\n",
                requested.display()
            ),
        );
        assert_eq!(
            Forge::at(gh)
                .in_background()
                .head_pull_requests_async(
                    root.path(),
                    "github.com",
                    &HeadPullRequestQuery::new(["agent/a"]),
                    Budget::new(Duration::from_millis(300), MAX_ANSWER_BYTES),
                    tokio::time::sleep,
                )
                .await,
            Err(dure_source_control::forge::ForgeUnavailable::NotAuthenticated.into())
        );
        assert!(!requested.exists());
    }

    #[tokio::test]
    async fn every_request_reads_current_credentials_at_ordinary_priority() {
        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "https://github.com/example/app.git");
        let gh = root.path().join("gh");
        let current = root.path().join("current");
        write_fixture_executable(
            &gh,
            format!(
                "#!/bin/sh\n\
                 if [ -r /proc/$$/stat ]; then nice=$(cut -d ' ' -f 19 /proc/$$/stat); else nice=$(ps -o nice= -p $$); fi\n\
                 if [ \"$1\" = auth ]; then [ \"$nice\" -lt 19 ] || exit 1; cat '{}'; exit; fi\n\
                 [ \"$nice\" -eq 19 ] || exit 1\n\
                 expected=$(cat '{}')\n\
                 [ \"$GH_TOKEN\" = \"$expected\" ] || exit 1\n\
                 printf 'HTTP/2.0 200 OK\\n\\n'\n\
                 printf '%s' '{{\"data\":{{\"repository\":{{\"nameWithOwner\":\"example/app\",\"b0\":{{\"nodes\":[]}}}}}}}}'\n",
                current.display(),
                current.display()
            ),
        );
        let forge = GhPullRequestForge::new(Forge::at(gh));
        let query = HeadPullRequestQuery::new(["agent/a"]);
        for value in ["", "fixture-first", "fixture-second"] {
            std::fs::write(&current, value).unwrap();
            let answer = forge.head_pull_requests(root.path(), &query).await;
            if value.is_empty() {
                assert_eq!(
                    answer,
                    Err(dure_source_control::forge::ForgeUnavailable::NotAuthenticated.into())
                );
            } else {
                assert_eq!(answer.unwrap().repository, "example/app");
            }
        }
    }

    #[tokio::test]
    async fn an_unsigned_response_retries_without_using_the_signed_in_reset() {
        use super::super::cadence::{HostBudget, after_refusal};
        use dure_source_control::forge::{ForgeRateLimit, ForgeUnavailable};

        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "https://github.com/example/app.git");
        let gh = root.path().join("gh");
        write_fixture_executable(
            &gh,
            "#!/bin/sh\nif [ \"$1\" = auth ]; then echo fixture-token; exit; fi\n\
             printf 'HTTP/2.0 403 Forbidden\r\nX-Ratelimit-Limit: 0\r\nX-Ratelimit-Remaining: 0\r\nX-Ratelimit-Resource: graphql\r\nX-Ratelimit-Reset: 1796518800\r\n\r\n{}'\n\
             echo 'API rate limit exceeded' >&2\nexit 1\n",
        );
        let refusal = GhPullRequestForge::new(Forge::at(gh))
            .head_pull_requests(root.path(), &HeadPullRequestQuery::new(["agent/a"]))
            .await
            .unwrap_err();
        assert_eq!(refusal, ForgeUnavailable::NotAuthenticated.into());

        let now = 1_796_515_200_000;
        let mut budget = HostBudget::default();
        budget.answered(
            Some(&ForgeRateLimit {
                limit: 5000,
                remaining: 4310,
                reset_at: "2026-12-06T01:00:00Z".into(),
            }),
            now,
        );
        assert!(budget.refused(refusal, now));
        assert_eq!(after_refusal(refusal, 1, &budget, now), now + 300_000);
        assert_eq!(budget.held(now + 300_000), None);
    }

    #[tokio::test]
    async fn enterprise_credentials_and_request_use_one_explicit_host() {
        for (host, variable, other) in [
            ("ghe.example", "GH_ENTERPRISE_TOKEN", "GH_TOKEN"),
            ("tenant.ghe.com", "GH_TOKEN", "GH_ENTERPRISE_TOKEN"),
        ] {
            let root = tempfile::tempdir().unwrap();
            fixture_repository(
                root.path(),
                &format!("ssh://git@{host}:2222/example/app.git"),
            );
            let gh = root.path().join("gh");
            write_fixture_executable(&gh, r#"#!/bin/sh
if [ "$1" = auth ]; then
    [ "$*" = 'auth token --hostname %HOST%' ] || exit 1
    echo fixture-enterprise-token
    exit
fi
[ "$GH_HOST" = %HOST% ] || exit 1
[ "$%VARIABLE%" = fixture-enterprise-token ] || exit 1
[ "$%OTHER%" != fixture-enterprise-token ] || exit 1
case "$*" in *fixture-enterprise-token*|*github.com*) exit 1 ;; esac
case "$*" in *'--hostname %HOST%') ;; *) exit 1 ;; esac
printf 'HTTP/2.0 200 OK\n\n{"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[]}}}}'
"#.replace("%HOST%", host).replace("%VARIABLE%", variable).replace("%OTHER%", other));
            assert_eq!(
                GhPullRequestForge::new(Forge::at(gh))
                    .head_pull_requests(root.path(), &HeadPullRequestQuery::new(["agent/a"]))
                    .await
                    .unwrap()
                    .repository,
                "example/app"
            );
        }
    }

    #[tokio::test]
    async fn a_local_remote_starts_no_gh() {
        let root = tempfile::tempdir().unwrap();
        fixture_repository(root.path(), "/srv/example/app.git");
        assert_eq!(
            GhPullRequestForge::new(Forge::at(root.path().join("must-not-run")))
                .head_pull_requests(root.path(), &HeadPullRequestQuery::new(["agent/a"]))
                .await,
            Err(ForgeUnavailable::NotHosted.into())
        );
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn an_older_enterprise_host_rejecting_reviews_gets_the_original_query_on_its_next_turn() {
    let root = tempfile::tempdir().unwrap();
    let gh = root.path().join("gh");
    crate::fixture_executable::write_fixture_executable(
        &gh,
        r#"#!/bin/sh
if [ "$1" = auth ]; then echo fixture-token; exit; fi
echo "$*" >> requests
case "$*" in *reviews*) echo '{"errors":[{"extensions":{"code":"undefinedField","fieldName":"viewerDidAuthor"}}]}'; exit 1 ;; esac
echo '{"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[{"number":12,"state":"OPEN","createdAt":"now","url":"open","headRefOid":"abc","statusCheckRollup":{"state":"FAILURE"}}]}}}}'
"#,
    );
    let forge = Forge::at(gh);
    let mut query = HeadPullRequestQuery::new(["agent/a"]);
    query.follow("agent/a");
    let ask = || {
        forge.head_pull_requests_async(
            root.path(),
            "old.example",
            &query,
            Budget::new(REQUEST_TIMEOUT, MAX_ANSWER_BYTES),
            tokio::time::sleep,
        )
    };
    assert!(ask().await.is_err());
    let answer = ask().await.unwrap();
    assert_eq!(
        answer.branches[0].1[0].checks.as_ref().unwrap().state,
        "FAILURE"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("requests"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}
