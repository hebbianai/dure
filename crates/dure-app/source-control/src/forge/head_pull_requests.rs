//! The pull requests whose head is any of a repository's branches, in one
//! request.
//!
//! Asking `gh pr list --head` once per branch spends a request per branch on
//! every pass, out of the hourly budget the person's own `gh` shares. One
//! GraphQL request with one alias per branch answers for all of them and
//! reports the remaining budget. In five measurements per query at 40 branches,
//! the timeline cost 2 points with or without the head and check rollup in
//! the same alias. A separate checks alias raised the cost to 3 points.
//!
//! GitHub's primary limit estimate (sum connection requests, divide by 100,
//! round) at 40 branches is (40 + 200 timelines) / 100 = 2 points.
//! Each followed branch adds 5 PRs x 2 pages x (1 + 10 comment counts).
//! For 0, 1 or 3 followed branches that is 240, 350 or 570 connection
//! requests, estimated at 2, 4 or 6 points respectively.
//!
//! Branch names travel as GraphQL variables (`-f b0=<branch>`), never inside
//! the query text, and `gh` fills in the repository from the directory it runs
//! in (`{owner}`, `{repo}`). The remote host is resolved before credential
//! lookup and pinned for the entire request.

use serde::Deserialize;
use serde_json::Value;
use std::future::Future;
use std::path::Path;
use std::time::Duration;

use super::{
    Forge, ForgeRefusal, ForgeUnavailable, is_argv_safe_branch, refusal, remaining, unavailable,
};
use crate::Budget;

const REVIEWS_PER_PAGE: usize = 10;
const REVIEW_FIELDS: &str = "nodes{url state submittedAt author{__typename login} viewerDidAuthor \
    authorCanPushToRepository commit{oid} comments(first:1){totalCount}}";

// An unknown field fails GraphQL validation before *any* resolver runs.
// Remember the host and use the original query from the next poll on.
static CHECKS_ONLY: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

impl Forge {
    /// Read the observer's query with a credential resolved afresh by `gh`.
    /// Both commands use the same repository host and inherited configuration. Only
    /// the API child receives the credential, in its environment, for this read.
    pub async fn head_pull_requests_async<Sleep, Slept>(
        &self,
        directory: &Path,
        host: &str,
        query: &HeadPullRequestQuery,
        budget: Budget,
        mut sleep: Sleep,
    ) -> Result<HeadPullRequests, ForgeRefusal>
    where
        Sleep: FnMut(Duration) -> Slept,
        Slept: Future<Output = ()>,
    {
        // gh can silently send an unsigned request when its keychain read
        // times out. Resolve once at ordinary priority, before the background
        // API child starts. gh selects environment/file/keychain credentials;
        // an applicable environment token skips its keychain lookup entirely.
        let mut credential = self.command(directory, &["auth", "token", "--hostname", host]);
        credential.background_priority(false);
        let token_output = hebbian_bounded_process::run_async(
            &credential,
            remaining(budget)?,
            16 * 1024,
            &mut sleep,
        )
        .await
        .map_err(|failure| match failure {
            hebbian_bounded_process::CommandFailure::ProgramNotFound => unavailable(failure),
            _ => ForgeUnavailable::NotAuthenticated.into(),
        })?;
        // This output may contain a credential in either stream. Never put
        // it in diagnostics or errors, including Debug formatting.
        let token = std::str::from_utf8(&token_output.stdout)
            .ok()
            .map(str::trim)
            .filter(|token| !token.is_empty() && !token.contains(char::is_whitespace));
        let token = token
            .filter(|_| token_output.status.success() && !token_output.exceeded_limit)
            .ok_or(ForgeUnavailable::NotAuthenticated)?;
        let checks_only = || {
            CHECKS_ONLY
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let args = query.arguments(!checks_only().contains(host));
        let mut command = self.command(directory, &args);
        command
            .arg("--include")
            .args(["--hostname", host])
            .env("GH_HOST", host)
            .env(
                if host == "github.com" || host.ends_with(".ghe.com") {
                    "GH_TOKEN"
                } else {
                    "GH_ENTERPRISE_TOKEN"
                },
                token,
            );
        drop(token_output);
        let output = hebbian_bounded_process::run_async(
            &command,
            remaining(budget)?,
            budget.output_limit(),
            sleep,
        )
        .await;
        drop(command);
        let output = output.map_err(unavailable)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let (headers, body) = stdout
            .split_once("\r\n\r\n")
            .or_else(|| stdout.split_once("\n\n"))
            .filter(|(headers, _)| headers.starts_with("HTTP/"))
            .unwrap_or(("", &stdout));
        let status = headers
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1));
        let header = |name: &str| {
            headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then(|| value.trim()))
        };
        if status == Some("401")
            || (status == Some("403")
                && header("x-ratelimit-limit").and_then(|value| value.parse::<u64>().ok())
                    == Some(0))
        {
            return Err(ForgeUnavailable::NotAuthenticated.into());
        }
        if output.exceeded_limit {
            return Err(ForgeUnavailable::Failed.into());
        }
        // gh can exit nonzero even when only an optional field was denied.
        let parsed = query
            .parse_body(body, !output.status.success())
            .map(|mut answer| {
                answer.date = header("date").map(str::to_owned);
                answer
            });
        if parsed.is_err()
            && body.contains("undefinedField")
            && let Ok(answer) = serde_json::from_str::<Value>(body)
            && answer["errors"].as_array().is_some_and(|errors| {
                errors
                    .iter()
                    .any(|e| e["extensions"]["code"] == "undefinedField")
            })
        {
            checks_only().insert(host.to_owned());
        }
        parsed.map_err(|error| {
            if output.status.success() {
                error.into()
            } else {
                refusal(&output.stderr)
            }
        })
    }
}

/// The most branches one request asks about.
pub const MAX_HEAD_BRANCHES: usize = 40;

/// Pull requests read per branch, newest first. A branch name reused after an
/// earlier pull request has more than one.
const PULL_REQUESTS_PER_BRANCH: usize = 5;

/// One request for the pull requests of up to [`MAX_HEAD_BRANCHES`] branches.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeadPullRequestQuery {
    branches: Vec<String>,
    revision: bool,
    followed: std::collections::BTreeSet<String>,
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
        Self {
            branches: asked,
            revision: false,
            followed: Default::default(),
        }
    }

    pub fn follow(&mut self, branch: &str) {
        self.followed.insert(branch.to_owned());
    }

    #[must_use]
    pub fn has_followers(&self) -> bool {
        !self.followed.is_empty()
    }

    #[must_use]
    pub fn branches(&self) -> &[String] {
        &self.branches
    }

    /// The `gh` arguments: `api graphql`, the repository placeholders, one
    /// variable per branch, then the query.
    #[must_use]
    pub fn arguments(&self, reviews_supported: bool) -> Vec<String> {
        let mut arguments: Vec<String> =
            ["api", "graphql", "-F", "owner={owner}", "-F", "name={repo}"]
                .map(String::from)
                .into();
        for (index, branch) in self.branches.iter().enumerate() {
            arguments.push("-f".into());
            arguments.push(format!("b{index}={branch}"));
        }
        arguments.push("-f".into());
        arguments.push(format!("query={}", self.text(reviews_supported)));
        arguments
    }

    #[must_use]
    pub fn with_revision(mut self) -> Self {
        self.revision = true;
        self
    }

    fn text(&self, reviews_supported: bool) -> String {
        let mut variables = String::from("$owner:String!,$name:String!");
        let mut fields = String::from("nameWithOwner defaultBranchRef{name}");
        for index in 0..self.branches.len() {
            variables.push_str(&format!(",$b{index}:String!"));
            let reviews = if reviews_supported && self.followed.contains(&self.branches[index]) {
                format!(
                    "author{{login}} reviews(last:{REVIEWS_PER_PAGE}){{{REVIEW_FIELDS}}} latestOpinionatedReviews(last:{REVIEWS_PER_PAGE},writersOnly:true){{{REVIEW_FIELDS}}} "
                )
            } else {
                String::new()
            };
            let revision = if self.revision {
                "isDraft baseRefName baseRefOid "
            } else {
                ""
            };
            fields.push_str(&format!(
                " b{index}:pullRequests(headRefName:$b{index},first:{PULL_REQUESTS_PER_BRANCH},\
                 orderBy:{{field:CREATED_AT,direction:DESC}}){{nodes{{number url state createdAt \
                 mergedAt mergeCommit{{oid}} closedAt isCrossRepository headRefOid {revision}statusCheckRollup{{state}} {reviews}\
                 timelineItems(last:10,itemTypes:[CLOSED_EVENT,REOPENED_EVENT]){{nodes{{__typename \
                 ... on ClosedEvent{{createdAt}} ... on ReopenedEvent{{createdAt}}}}}}}}}}"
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
        self.parse_body(answer, false)
    }

    fn parse_body(
        &self,
        answer: &str,
        gh_failed: bool,
    ) -> Result<HeadPullRequests, ForgeUnavailable> {
        let answer: Value = serde_json::from_str(answer).map_err(|_| ForgeUnavailable::Failed)?;
        let data = &answer["data"];
        if data["rateLimit"]["limit"].as_u64() == Some(0) {
            return Err(ForgeUnavailable::NotAuthenticated);
        }
        let repository = &data["repository"];
        let name = repository["nameWithOwner"]
            .as_str()
            .ok_or(ForgeUnavailable::Failed)?
            .to_owned();
        let errors = match answer.get("errors") {
            None => &[][..],
            Some(Value::Array(errors)) => errors.as_slice(),
            _ => return Err(ForgeUnavailable::Failed),
        };
        if gh_failed && errors.is_empty() {
            return Err(ForgeUnavailable::Failed);
        }
        // Discard denied optional fields even if the host supplied partial data.
        let mut denied_merges = std::collections::BTreeSet::new();
        let mut denied_reviews = std::collections::BTreeSet::new();
        let mut denied = std::collections::BTreeSet::new();
        for error in errors {
            let Some([root, alias, nodes, index, field, ..]) =
                error["path"].as_array().map(Vec::as_slice)
            else {
                return Err(ForgeUnavailable::Failed);
            };
            if root != "repository" || nodes != "nodes" {
                return Err(ForgeUnavailable::Failed);
            }
            let fields = match field.as_str() {
                Some("reviews" | "latestOpinionatedReviews" | "author") => &mut denied_reviews,
                Some("mergeCommit") => &mut denied_merges,
                Some("statusCheckRollup") => &mut denied,
                _ => return Err(ForgeUnavailable::Failed),
            };
            fields.insert((
                alias.as_str().ok_or(ForgeUnavailable::Failed)?,
                index.as_u64().ok_or(ForgeUnavailable::Failed)?,
            ));
        }
        let mut branches = Vec::with_capacity(self.branches.len());
        for (index, branch) in self.branches.iter().enumerate() {
            let alias = format!("b{index}");
            let nodes = repository[&alias]["nodes"]
                .as_array()
                .ok_or(ForgeUnavailable::Failed)?;
            let mut pull_requests = Vec::with_capacity(nodes.len());
            for (position, node) in nodes.iter().enumerate() {
                let mut pull =
                    HeadPullRequest::deserialize(node).map_err(|_| ForgeUnavailable::Failed)?;
                if pull.merged_at.is_some()
                    && !denied_merges.contains(&(alias.as_str(), position as u64))
                {
                    pull.merge_commit = node["mergeCommit"]["oid"].as_str().map(str::to_owned);
                }
                if self.revision {
                    pull.revision = HeadRevision::deserialize(node).ok();
                }
                if pull.state == "OPEN" {
                    let unread = denied.contains(&(alias.as_str(), position as u64));
                    if !unread {
                        pull.checks = HeadPullRequestChecks::from_node(node);
                    }
                    // A null rollup means no checks only if GitHub could
                    // read it. The observer ignores unknown check states.
                    if pull.checks.is_none() && (unread || !node["statusCheckRollup"].is_null()) {
                        pull.checks = pull.revision.as_ref().map(|rev| HeadPullRequestChecks {
                            head_commit: rev.head_ref_oid.clone(),
                            state: "UNKNOWN".into(),
                        });
                    }
                }
                if pull.state == "OPEN"
                    && !pull.is_cross_repository
                    && !denied_reviews.contains(&(alias.as_str(), position as u64))
                {
                    pull.reviews = HeadReview::from_node(node).map(|nodes| HeadReviews {
                        nodes,
                        decisions_complete: node["latestOpinionatedReviews"]["nodes"]
                            .as_array()
                            .is_some_and(|rows| rows.len() < REVIEWS_PER_PAGE),
                    });
                }
                pull_requests.push(pull);
            }
            branches.push((branch.clone(), pull_requests));
        }
        Ok(HeadPullRequests {
            date: None,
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
    /// HTTP Date, for comparing review times to the local switch time.
    pub date: Option<String>,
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

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HeadRevision {
    pub head_ref_oid: String,
    pub base_ref_name: String,
    pub base_ref_oid: String,
    pub is_draft: bool,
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
    #[serde(skip)]
    pub merge_commit: Option<String>,
    #[serde(default)]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub timeline_items: HeadPullRequestTimeline,
    /// The head lives in a fork that only shares the branch name.
    #[serde(default)]
    pub is_cross_repository: bool,
    #[serde(skip)]
    pub revision: Option<HeadRevision>,
    #[serde(skip)]
    pub checks: Option<HeadPullRequestChecks>,
    #[serde(skip)]
    pub reviews: Option<HeadReviews>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeadReviews {
    pub nodes: Vec<HeadReview>,
    /// Only a short page can rule out a standing request by absence.
    pub decisions_complete: bool,
}

/// Submitted reviews, including inactive ones that can supersede a request.
/// The numeric fragment, scoped to this exact PR, is stable across edits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeadReview {
    pub id: String,
    pub author: String,
    pub submitted_at: String,
    pub commit: String,
    pub changes: bool,
    pub opinionated: bool,
    pub on_decision_page: bool,
    pub feedback: bool,
    pub trusted: bool,
    pub bot: bool,
}

impl HeadReview {
    fn from_node(pr: &Value) -> Option<Vec<Self>> {
        let author = pr["author"]["login"].as_str()?;
        let url = pr["url"].as_str()?;
        let mut seen = std::collections::BTreeSet::new();
        let recent = pr["reviews"]["nodes"].as_array()?;
        // Read decisions first so a review on both pages keeps that evidence.
        Some(
            pr["latestOpinionatedReviews"]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| (r, true))
                .chain(recent.iter().map(|r| (r, false)))
                .filter_map(|(r, on_decision_page)| {
                    let login = r["author"]["login"].as_str().unwrap_or_default();
                    let id = r["url"]
                        .as_str()?
                        .strip_prefix(url)?
                        .strip_prefix("#pullrequestreview-")?;
                    if id.parse::<u64>().ok()?.to_string() != id || !seen.insert(id) {
                        return None;
                    }
                    // Even when GitHub no longer has the commit or author,
                    // a dismissal still identifies the message to withdraw.
                    let commit = r["commit"]["oid"].as_str().unwrap_or_default();
                    let state = r["state"].as_str()?;
                    let changes = state == "CHANGES_REQUESTED";
                    let eligible = !login.is_empty()
                        && !login.eq_ignore_ascii_case(author)
                        && r["viewerDidAuthor"] == false
                        && matches!(commit.len(), 40 | 64)
                        && commit.bytes().all(|b| b.is_ascii_hexdigit());
                    Some(Self {
                        id: id.into(),
                        author: login.to_ascii_lowercase(),
                        commit: commit.into(),
                        submitted_at: r["submittedAt"].as_str()?.into(),
                        changes,
                        on_decision_page,
                        opinionated: matches!(
                            state,
                            "APPROVED" | "DISMISSED" | "CHANGES_REQUESTED"
                        ),
                        // An approval needs inline comments. We never fetch the body to detect prose alone.
                        feedback: eligible
                            && (changes
                                || state == "COMMENTED"
                                || (state == "APPROVED"
                                    && r["comments"]["totalCount"].as_u64()? > 0)),
                        trusted: r["author"]["__typename"] == "User"
                            && r["authorCanPushToRepository"] == true,
                        bot: r["author"]["__typename"] == "Bot",
                    })
                })
                .collect(),
        )
    }
}

/// The host can add rollup states without invalidating the rest of a batch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeadPullRequestChecks {
    pub head_commit: String,
    pub state: String,
}

impl HeadPullRequestChecks {
    fn from_node(node: &Value) -> Option<Self> {
        Some(Self {
            head_commit: node["headRefOid"].as_str()?.to_owned(),
            state: node["statusCheckRollup"]["state"].as_str()?.to_owned(),
        })
    }
}

/// The latest close and reopen events, including cycles between polls.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
pub struct HeadPullRequestTimeline {
    pub nodes: Vec<Option<HeadPullRequestEvent>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "__typename", rename_all_fields = "camelCase")]
pub enum HeadPullRequestEvent {
    #[serde(rename = "ClosedEvent")]
    Closed { created_at: String },
    #[serde(rename = "ReopenedEvent")]
    Reopened { created_at: String },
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
        let arguments = query.arguments(true);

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
    fn each_branch_asks_for_only_the_head_and_check_rollup_with_the_timeline() {
        let text = HeadPullRequestQuery::new(["a", "b"]).text(true);
        assert_eq!(
            text.matches("headRefOid statusCheckRollup{state}").count(),
            2
        );
        assert_eq!(text.matches(":pullRequests(").count(), 2);
        assert!(!text.contains("states:[OPEN]"));
        assert!(!text.contains("contexts"));
    }

    #[test]
    fn without_followers_the_query_is_byte_for_byte_the_checks_query() {
        assert_eq!(
            HeadPullRequestQuery::new(["a"]).text(true),
            "query($owner:String!,$name:String!,$b0:String!){repository(owner:$owner,name:$name){nameWithOwner defaultBranchRef{name} b0:pullRequests(headRefName:$b0,first:5,orderBy:{field:CREATED_AT,direction:DESC}){nodes{number url state createdAt mergedAt mergeCommit{oid} closedAt isCrossRepository headRefOid statusCheckRollup{state} timelineItems(last:10,itemTypes:[CLOSED_EVENT,REOPENED_EVENT]){nodes{__typename ... on ClosedEvent{createdAt} ... on ReopenedEvent{createdAt}}}}}} rateLimit{limit remaining resetAt}}"
        );
    }

    #[test]
    fn ten_outside_reviews_do_not_hide_a_writers_latest_request() {
        let outside: Vec<_> = (1..=10).map(|n| serde_json::json!({
            "url":format!("pr#pullrequestreview-{n}"),"author":{"__typename":"User","login":"outsider"},
            "viewerDidAuthor":false,"authorAssociation":"MEMBER","authorCanPushToRepository":false,
            "state":"COMMENTED","submittedAt":"now","commit":{"oid":"a".repeat(40)}
        })).collect();
        let mut request = outside[0].clone();
        request["url"] = serde_json::json!("pr#pullrequestreview-11");
        request["state"] = serde_json::json!("CHANGES_REQUESTED");
        request["authorCanPushToRepository"] = serde_json::json!(true);
        let mut pr = serde_json::json!({"url":"pr","author":{"login":"author"},
            "reviews":{"nodes":outside},"latestOpinionatedReviews":{"nodes":[request]}});
        let parsed = HeadReview::from_node(&pr).unwrap();
        assert_eq!(parsed.len(), 11);
        assert_eq!(parsed.iter().filter(|r| r.trusted && r.changes).count(), 1);
        pr["reviews"]["nodes"][0] = request;
        assert_eq!(HeadReview::from_node(&pr).unwrap().len(), 10);
    }

    #[test]
    fn cross_repository_and_denied_author_never_supply_reviews() {
        let query = HeadPullRequestQuery::new(["a"]);
        let mut answer = serde_json::json!({"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[
            {"number":12,"state":"OPEN","createdAt":"now","url":"pr","isCrossRepository":true,
             "author":{"login":"owner"},"reviews":{"nodes":[]},"headRefOid":"abc","statusCheckRollup":{"state":"FAILURE"}}]}}}});
        for cross in [true, false] {
            if !cross {
                answer["data"]["repository"]["b0"]["nodes"][0]["isCrossRepository"] =
                    serde_json::json!(false);
                answer["errors"] =
                    serde_json::json!([{"path":["repository","b0","nodes",0,"author"]}]);
            }
            let parsed = query.parse(&answer.to_string()).unwrap();
            let pr = &parsed.branches[0].1[0];
            assert!(pr.reviews.is_none());
            assert_eq!(pr.checks.as_ref().unwrap().state, "FAILURE");
        }
    }

    #[test]
    fn reviews_are_bounded_and_optional_and_never_ask_for_text() {
        let mut query = HeadPullRequestQuery::new(["a"]);
        query.follow("a");
        assert_eq!(
            query.text(false),
            HeadPullRequestQuery::new(["a"]).text(true)
        );
        let text = query.text(true);
        assert!(text.contains("reviews(last:10)"));
        assert!(text.contains("viewerDidAuthor"));
        assert!(text.contains("authorCanPushToRepository"));
        assert_eq!(text.matches("author{__typename login}").count(), 2);
        assert!(!text.contains("authorAssociation"));
        assert!(text.contains("latestOpinionatedReviews(last:10,writersOnly:true)"));
        assert!(!text.contains("body") && !text.contains("title"));
        let mut answer = serde_json::json!({"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[
            {"number":12,"state":"OPEN","createdAt":"now","url":"open",
            "headRefOid":"abc","statusCheckRollup":{"state":"FAILURE"}}]}}}});
        for errors in [
            serde_json::json!([]),
            serde_json::json!([{"path":["repository","b0","nodes",0,"author"]}]),
            serde_json::json!([{"path":["repository","b0","nodes",0,"latestOpinionatedReviews","nodes",0,"author"]}]),
            serde_json::json!([{"path":["repository","b0","nodes",0,"reviews"]}]),
        ] {
            answer["errors"] = errors;
            let parsed = query.parse(&answer.to_string()).unwrap();
            assert_eq!(
                parsed.branches[0].1[0].checks.as_ref().unwrap().state,
                "FAILURE"
            );
        }
    }

    #[test]
    fn dismissal_remains_known_even_when_the_reviewed_commit_is_gone() {
        let pr = serde_json::json!({"url":"https://github.com/example/app/pull/12","author":{"login":"author"},
            "reviews":{"nodes":[{"url":"https://github.com/example/app/pull/12#pullrequestreview-19",
                "state":"DISMISSED","author":{"login":"reviewer"},"authorAssociation":"OWNER",
                "submittedAt":"2026-12-01T00:00:00Z","viewerDidAuthor":false,"commit":null}]}});
        let reviews = HeadReview::from_node(&pr).unwrap();
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].id, "19");
        assert!(!reviews[0].feedback);
    }

    #[test]
    fn each_alias_asks_for_bounded_close_and_reopen_times() {
        let text = HeadPullRequestQuery::new(["a", "b"]).text(true);
        assert_eq!(
            text.matches("timelineItems(last:10,itemTypes:[CLOSED_EVENT,REOPENED_EVENT])")
                .count(),
            2
        );
        assert!(text.contains("... on ClosedEvent{createdAt}"));
        assert!(text.contains("... on ReopenedEvent{createdAt}"));
    }

    #[test]
    fn only_open_pulls_have_rollups_and_unknown_states_do_not_break_a_batch() {
        let query = HeadPullRequestQuery::new(["agent/a"]);
        let response = serde_json::json!({"data":{"repository":{
            "nameWithOwner":"example/app",
            "b0":{"nodes":[
                {"number":13,"state":"CLOSED","createdAt":"now","url":"closed",
                 "headRefOid":"aaa","statusCheckRollup":{"state":"SUCCESS"}},
                {"number":12,"state":"OPEN","createdAt":"now","url":"open",
                 "headRefOid":"abc","statusCheckRollup":{"state":"FUTURE"}},
                {"number":11,"state":"OPEN","createdAt":"now","url":"none",
                 "headRefOid":"def","statusCheckRollup":null},
                {"number":10,"state":"MERGED","createdAt":"now","url":"merged",
                 "headRefOid":"bbb","statusCheckRollup":{"state":"PENDING"}}
            ]}
        }}});
        let answer = query.parse(&response.to_string()).unwrap();
        let pulls = &answer.branches[0].1;
        assert!(pulls[0].checks.is_none());
        assert_eq!(pulls[1].checks.as_ref().unwrap().state, "FUTURE");
        assert_eq!(pulls[1].checks.as_ref().unwrap().head_commit, "abc");
        assert!(pulls[2].checks.is_none());
        assert!(pulls[3].checks.is_none());
    }

    #[test]
    fn only_rollup_errors_can_leave_a_usable_answer() {
        use serde_json::json;
        let query = HeadPullRequestQuery::new(["agent/a"]);
        let mut answer = json!({
            "data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[
                {"number":12,"state":"OPEN","createdAt":"now","url":"open",
                 "headRefOid":"abc","statusCheckRollup":{"state":"FAILURE"}}
            ]}}},
            "errors":[{"path":["repository","b0","nodes",0,"statusCheckRollup","state"]}]
        });
        let parsed = query.parse(&answer.to_string()).unwrap();
        assert!(parsed.branches[0].1[0].checks.is_none());
        for error in [
            json!({"path":["repository","b0","nodes",0,"timelineItems"]}),
            json!({"message":"access denied"}),
        ] {
            answer["errors"] = json!([answer["errors"][0], error]);
            assert_eq!(
                query.parse(&answer.to_string()),
                Err(ForgeUnavailable::Failed)
            );
        }
    }

    #[test]
    fn an_answer_reads_per_branch_with_the_remaining_budget() {
        let query = HeadPullRequestQuery::new(["agent/merged", "agent/none"]);
        let answer = r#"{"data":{"repository":{"nameWithOwner":"example/app",
            "defaultBranchRef":{"name":"main"},
            "b0":{"nodes":[{"number":12,"url":"https://github.com/example/app/pull/12","state":"MERGED",
              "createdAt":"2026-12-06T00:19:27Z","mergedAt":"2026-12-06T06:52:28Z","mergeCommit":{"oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
              "closedAt":"2026-12-06T06:52:28Z","isCrossRepository":false}]},
            "b1":{"nodes":[]}},
          "rateLimit":{"limit":5000,"remaining":4546,"resetAt":"2026-12-06T09:25:46Z","cost":1}}}"#;

        assert_eq!(
            query.parse(answer),
            Ok(HeadPullRequests {
                date: None,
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
                            merge_commit: Some("a".repeat(40)),
                            closed_at: Some("2026-12-06T06:52:28Z".into()),
                            timeline_items: Default::default(),
                            is_cross_repository: false,
                            revision: None,
                            checks: None,
                            reviews: None,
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

    #[test]
    fn a_zero_graphql_budget_is_not_authenticated_even_without_repository_data() {
        assert_eq!(
            HeadPullRequestQuery::new(["agent/a"]).parse(
                r#"{"data":{"rateLimit":{"limit":0,"remaining":0,"resetAt":"2026-12-06T01:00:00Z"}}}"#
            ),
            Err(ForgeUnavailable::NotAuthenticated)
        );
    }
}
#[cfg(test)]
#[test]
fn pull_request_revision_survives_missing_checks() {
    let query = HeadPullRequestQuery::new(["topic"]).with_revision();
    assert!(query.text(true).contains("isDraft baseRefName baseRefOid"));
    let reply = serde_json::json!({"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[
        {"number":12,"url":"url","state":"OPEN","createdAt":"date","isDraft":false,"headRefOid":"a".repeat(40),"baseRefName":"main","baseRefOid":"b".repeat(40)}
    ]}}}});
    let response = query.parse(&reply.to_string()).unwrap();
    let revision = response.branches[0].1[0].revision.as_ref().unwrap();
    assert!(!revision.is_draft);
    assert_eq!(revision.base_ref_name, "main");
    assert_eq!(revision.head_ref_oid, "a".repeat(40));
}

#[cfg(test)]
#[test]
fn pull_request_a_denied_rollup_is_not_a_head_without_checks() {
    let query = HeadPullRequestQuery::new(["topic"]).with_revision();
    let reply = serde_json::json!({"data":{"repository":{"nameWithOwner":"example/app","b0":{"nodes":[
        {"number":12,"url":"url","state":"OPEN","createdAt":"date","isDraft":false,"headRefOid":"a".repeat(40),"baseRefName":"main","baseRefOid":"b".repeat(40),"statusCheckRollup":null}
    ]}}},"errors":[{"path":["repository","b0","nodes",0,"statusCheckRollup"]}]});
    let response = query.parse(&reply.to_string()).unwrap();
    let pull = &response.branches[0].1[0];
    assert!(pull.revision.is_some());
    assert_eq!(pull.checks.as_ref().unwrap().state, "UNKNOWN");
}
