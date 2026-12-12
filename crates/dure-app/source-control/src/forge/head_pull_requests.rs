//! The pull requests whose head is any of a repository's branches, in one
//! request.
//!
//! Asking `gh pr list --head` once per branch spends a request per branch on
//! every pass, out of the hourly budget the person's own `gh` shares. One
//! GraphQL request with an alias per branch answers for all of them at the
//! same cost, and says how much of that budget is left.
//!
//! Branch names travel as GraphQL variables (`-f b0=<branch>`), never inside
//! the query text, and `gh` fills in the repository from the directory it runs
//! in (`{owner}`, `{repo}`), so Dure parses no remote URL.

use serde::Deserialize;
use serde_json::Value;

use super::{ForgeUnavailable, is_argv_safe_branch};

/// The most branches one request asks about.
pub const MAX_HEAD_BRANCHES: usize = 40;

/// Pull requests read per branch, newest first. A branch name reused after an
/// earlier pull request has more than one.
const PULL_REQUESTS_PER_BRANCH: usize = 5;

/// One request for the pull requests of up to [`MAX_HEAD_BRANCHES`] branches.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeadPullRequestQuery {
    branches: Vec<String>,
}

impl HeadPullRequestQuery {
    /// A query for the distinct branches given, in order, up to
    /// [`MAX_HEAD_BRANCHES`]. A branch [`is_argv_safe_branch`] refuses is
    /// left out; [`HeadPullRequestQuery::branches`] says what is asked.
    #[must_use]
    pub fn new<I, B>(branches: I) -> Self
    where
        I: IntoIterator<Item = B>,
        B: Into<String>,
    {
        let mut asked: Vec<String> = Vec::new();
        for branch in branches {
            let branch = branch.into();
            if asked.len() == MAX_HEAD_BRANCHES {
                break;
            }
            if is_argv_safe_branch(&branch) && !asked.contains(&branch) {
                asked.push(branch);
            }
        }
        Self { branches: asked }
    }

    #[must_use]
    pub fn branches(&self) -> &[String] {
        &self.branches
    }

    /// The `gh` arguments: `api graphql`, the repository placeholders, one
    /// variable per branch, then the query.
    #[must_use]
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments: Vec<String> =
            ["api", "graphql", "-F", "owner={owner}", "-F", "name={repo}"]
                .map(String::from)
                .into();
        for (index, branch) in self.branches.iter().enumerate() {
            arguments.push("-f".into());
            arguments.push(format!("b{index}={branch}"));
        }
        arguments.push("-f".into());
        arguments.push(format!("query={}", self.text()));
        arguments
    }

    fn text(&self) -> String {
        let mut variables = String::from("$owner:String!,$name:String!");
        let mut fields = String::from("nameWithOwner defaultBranchRef{name}");
        for index in 0..self.branches.len() {
            variables.push_str(&format!(",$b{index}:String!"));
            fields.push_str(&format!(
                " b{index}:pullRequests(headRefName:$b{index},first:{PULL_REQUESTS_PER_BRANCH},\
                 orderBy:{{field:CREATED_AT,direction:DESC}}){{nodes{{number url state createdAt \
                 mergedAt closedAt isCrossRepository}}}}"
            ));
        }
        format!(
            "query({variables}){{repository(owner:$owner,name:$name){{{fields}}} \
             rateLimit{{limit remaining resetAt}}}}"
        )
    }

    /// Read `gh`'s answer. An answer without the repository or without one
    /// of the asked branches is [`ForgeUnavailable::Failed`].
    pub fn parse(&self, answer: &str) -> Result<HeadPullRequests, ForgeUnavailable> {
        let answer: Value = serde_json::from_str(answer).map_err(|_| ForgeUnavailable::Failed)?;
        let data = &answer["data"];
        let repository = &data["repository"];
        let name = repository["nameWithOwner"]
            .as_str()
            .ok_or(ForgeUnavailable::Failed)?
            .to_owned();
        let mut branches = Vec::with_capacity(self.branches.len());
        for (index, branch) in self.branches.iter().enumerate() {
            let nodes = repository[format!("b{index}").as_str()]["nodes"].clone();
            let pull_requests: Vec<HeadPullRequest> =
                serde_json::from_value(nodes).map_err(|_| ForgeUnavailable::Failed)?;
            branches.push((branch.clone(), pull_requests));
        }
        Ok(HeadPullRequests {
            repository: name,
            default_branch: repository["defaultBranchRef"]["name"]
                .as_str()
                .map(str::to_owned),
            branches,
            rate_limit: serde_json::from_value(data["rateLimit"].clone()).ok(),
        })
    }
}

/// What the host said about one repository's branches.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeadPullRequests {
    /// The repository as the host names it, `owner/name`.
    pub repository: String,
    /// The branch pull requests merge into by default. A pull request never
    /// comes from it.
    pub default_branch: Option<String>,
    /// Each asked branch with its pull requests, newest first.
    pub branches: Vec<(String, Vec<HeadPullRequest>)>,
    /// The person's GraphQL budget after this request, when the host said.
    pub rate_limit: Option<ForgeRateLimit>,
}

/// One pull request, as the host names its facts.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HeadPullRequest {
    pub number: u64,
    pub url: String,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    /// RFC 3339 times, as the host gives them.
    pub created_at: String,
    #[serde(default)]
    pub merged_at: Option<String>,
    #[serde(default)]
    pub closed_at: Option<String>,
    /// The head lives in a fork that only shares the branch name.
    #[serde(default)]
    pub is_cross_repository: bool,
}

/// How much of the person's hourly GraphQL budget is left, and when it resets.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRateLimit {
    pub limit: u64,
    pub remaining: u64,
    pub reset_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_asks_each_distinct_safe_branch_once_up_to_the_limit() {
        let query = HeadPullRequestQuery::new(["agent/a", "-flag", "agent/b", "agent/a"]);
        assert_eq!(query.branches(), ["agent/a", "agent/b"]);

        let many = HeadPullRequestQuery::new((0..60).map(|index| format!("agent/{index}")));
        assert_eq!(many.branches().len(), MAX_HEAD_BRANCHES);
        assert_eq!(many.branches()[0], "agent/0");
    }

    #[test]
    fn branches_travel_as_variables_and_never_inside_the_query_text() {
        let query = HeadPullRequestQuery::new(["agent/a", "fix\"}{evil"]);
        let arguments = query.arguments();

        assert_eq!(
            arguments[..8],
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
        assert_eq!(arguments[8..10], ["-f", "b1=fix\"}{evil"]);
        let text = arguments.last().unwrap();
        assert!(
            text.starts_with("query=query($owner:String!,$name:String!,$b0:String!,$b1:String!)")
        );
        assert!(text.contains("b1:pullRequests(headRefName:$b1,first:5,"));
        assert!(text.contains("nameWithOwner defaultBranchRef{name}"));
        assert!(text.contains("rateLimit{limit remaining resetAt}"));
        assert!(!text.contains("agent/a") && !text.contains("evil"));
    }

    #[test]
    fn an_answer_reads_per_branch_with_the_remaining_budget() {
        let query = HeadPullRequestQuery::new(["agent/merged", "agent/none"]);
        let answer = r#"{"data":{"repository":{"nameWithOwner":"example/app",
            "defaultBranchRef":{"name":"main"},
            "b0":{"nodes":[{"number":12,"url":"https://github.com/example/app/pull/12","state":"MERGED",
              "createdAt":"2026-12-06T00:19:27Z","mergedAt":"2026-12-06T06:52:28Z",
              "closedAt":"2026-12-06T06:52:28Z","isCrossRepository":false}]},
            "b1":{"nodes":[]}},
          "rateLimit":{"limit":5000,"remaining":4546,"resetAt":"2026-12-06T09:25:46Z","cost":1}}}"#;

        assert_eq!(
            query.parse(answer),
            Ok(HeadPullRequests {
                repository: "example/app".into(),
                default_branch: Some("main".into()),
                branches: vec![
                    (
                        "agent/merged".into(),
                        vec![HeadPullRequest {
                            number: 12,
                            url: "https://github.com/example/app/pull/12".into(),
                            state: "MERGED".into(),
                            created_at: "2026-12-06T00:19:27Z".into(),
                            merged_at: Some("2026-12-06T06:52:28Z".into()),
                            closed_at: Some("2026-12-06T06:52:28Z".into()),
                            is_cross_repository: false,
                        }]
                    ),
                    ("agent/none".into(), vec![]),
                ],
                rate_limit: Some(ForgeRateLimit {
                    limit: 5000,
                    remaining: 4546,
                    reset_at: "2026-12-06T09:25:46Z".into(),
                }),
            })
        );
    }

    #[test]
    fn an_answer_missing_the_repository_or_a_branch_is_a_failure() {
        let query = HeadPullRequestQuery::new(["agent/a"]);
        for answer in [
            "not json",
            r#"{"data":{"repository":null}}"#,
            r#"{"data":{"repository":{"nameWithOwner":"example/app"}}}"#,
            r#"{"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[{"number":"x"}]}}}}"#,
        ] {
            assert_eq!(
                query.parse(answer),
                Err(ForgeUnavailable::Failed),
                "{answer}"
            );
        }
        // A missing budget or default branch is not a failure: the facts are
        // still the host's.
        let answer = r#"{"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[]}}}}"#;
        let parsed = query.parse(answer).unwrap();
        assert_eq!(parsed.rate_limit, None);
        assert_eq!(parsed.default_branch, None);
    }
}
