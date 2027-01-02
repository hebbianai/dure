//! Reading the pull request and checks for the desktop team view.
//!
//! How `gh` is run, which branch names may become argv and what its refusals
//! mean live in `dure_source_control::forge`, which `hmux mobile-gateway`
//! asks with too. This file holds the desktop's own questions and answers.

use std::path::Path;
use std::time::Duration;

use dure_source_control::forge::{is_argv_safe_branch, Forge, ForgeRefusal, ForgeUnavailable};
use dure_source_control::Budget;
use serde::{Deserialize, Serialize};

/// How long one host round trip may take. This one crosses the network, unlike
/// every other read in this file's neighbourhood.
const FORGE_TIMEOUT: Duration = Duration::from_secs(60);

/// Maximum size of a host response.
const FORGE_OUTPUT_LIMIT: usize = 16 * 1024 * 1024;

/// One host round trip: `gh` on this process's `PATH`, inside its own budget.
fn run_gh(worktree: &Path, arguments: &[&str]) -> Result<String, ForgeUnavailable> {
    Forge::on_path()
        .run(worktree, arguments, budget())
        .map_err(ForgeRefusal::reason)
}

fn budget() -> Budget {
    Budget::new(FORGE_TIMEOUT, FORGE_OUTPUT_LIMIT)
}

/// What the host says about this branch.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    /// `OPEN` / `CLOSED` / `MERGED`, as the host names it.
    pub state: String,
    pub url: String,
    pub is_draft: bool,
    pub base_ref: String,
    /// Review requests for individual users exclude teams, which have no login.
    pub requested_reviewers: Vec<String>,
    /// 호스트의 리뷰 판정. `APPROVED` / `CHANGES_REQUESTED` / `REVIEW_REQUIRED`,
    /// 그리고 아무도 아직 안 본 PR 은 빈 문자열이다 — 호스트가 부르는 그대로.
    pub review_decision: String,
    /// What the host's checks say, when they could be asked.
    ///
    /// `None` is not "no checks". A repository with no CI answers with an
    /// empty run rather than silence, and a screen that folds the two together
    /// says "no checks configured" about a question that failed to go out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<ChecksSummary>,
}

/// How this review's checks stand. Figma 3050:81530's "체크 2/2 통과".
///
/// Counts rather than a verdict, because the verdict a person wants depends on
/// what they are about to do: 3/4 with one still running is a reason to wait,
/// and 3/4 with one failed is a reason to look.
#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChecksSummary {
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    /// Still running, or queued. Neither passed nor failed yet.
    pub pending: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequestRow {
    number: u64,
    title: String,
    state: String,
    url: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    base_ref_name: String,
    #[serde(default)]
    review_requests: Vec<ReviewRequestRow>,
    /// 호스트의 리뷰 판정. 빈 문자열은 "아무도 아직 안 봤다" 다.
    #[serde(default)]
    review_decision: String,
}

#[derive(Deserialize)]
struct ReviewRequestRow {
    #[serde(default)]
    login: String,
}

/// The answer to "is there a review open on this branch".
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ForgeReview {
    /// There is one. `None` inside is impossible here — the variant carries it.
    Open(PullRequest),
    /// The host found no pull request for this branch.
    None,
    Unavailable { reason: ForgeUnavailable },
}

/// The review open on this worktree's branch, if there is one.
#[must_use]
pub fn review(worktree: &str, branch: &str) -> ForgeReview {
    let row = match Forge::on_path().read_review::<PullRequestRow>(
        Path::new(worktree),
        branch,
        "number,title,state,url,isDraft,baseRefName,reviewRequests,reviewDecision",
        budget(),
    ) {
        Ok(Some(row)) => row,
        Ok(None) => return ForgeReview::None,
        Err(reason) => return ForgeReview::Unavailable { reason },
    };
    ForgeReview::Open(PullRequest {
        number: row.number,
        title: row.title,
        state: row.state,
        url: row.url,
        is_draft: row.is_draft,
        base_ref: row.base_ref_name,
        requested_reviewers: row
            .review_requests
            .into_iter()
            .map(|request| request.login)
            .filter(|login| !login.is_empty())
            .collect(),
        review_decision: row.review_decision,
        // Asked here rather than by the caller, so one screen never shows a
        // review from one moment beside checks from another.
        checks: checks(worktree, branch),
    })
}

/// One check run, as `gh pr checks --json` reports it.
#[derive(Deserialize)]
struct CheckRow {
    /// `pass` / `fail` / `pending` / `skipping` / `cancel`. `gh` buckets the
    /// host's many states into these, which is exactly the grouping a summary
    /// needs — doing it here from raw conclusions would be a second opinion.
    #[serde(default)]
    bucket: String,
}

/// What this branch's checks say.
///
/// A separate call from [`review`] because it is a separate question and a
/// separate cost: `pr list` answers from one API read, and checks walk every
/// run on the head commit. A failed check lookup still leaves the review available.
///
/// `None` when the checks could not be asked at all. It is deliberately not an
/// empty summary: a repository with no CI answers with zero runs, and the two
/// facts send a person to different places.
pub fn checks(worktree: &str, branch: &str) -> Option<ChecksSummary> {
    if !is_argv_safe_branch(branch) {
        return None;
    }
    let output = run_gh(
        Path::new(worktree),
        &["pr", "checks", branch, "--json", "bucket"],
    );
    // `gh pr checks` exits non-zero when a check has failed — that is an answer,
    // not a failure to ask, and `run_gh` cannot tell the two apart. So a refusal
    // here only means the summary is absent, which is what the screen draws.
    let rows: Vec<CheckRow> = serde_json::from_str(output.ok()?.trim()).ok()?;
    let mut summary = ChecksSummary {
        total: u32::try_from(rows.len()).unwrap_or(u32::MAX),
        ..ChecksSummary::default()
    };
    for row in rows {
        match row.bucket.as_str() {
            "pass" => summary.passed += 1,
            "fail" => summary.failed += 1,
            // `skipping` and `cancel` are neither. Counting them as passed
            // would put "4/4 통과" over a run that never executed.
            "pending" => summary.pending += 1,
            _ => {}
        }
    }
    Some(summary)
}
