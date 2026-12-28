// The pull requests the backend observed for each Run, as `dure runs` prints
// them. Older backends omit checks and may report only opening and merge times.

import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { ageAgo, repositoryDisplay } from "./phrases.mjs";

/** Why a repository's pull requests are not observed now. */
const UNOBSERVED = Object.freeze({
  reader_missing: "the GitHub CLI (gh) is not installed on the backend's host",
  not_authenticated: "the GitHub CLI is not signed in on the backend's host; run gh auth login there",
  not_hosted: "it has no GitHub remote gh can use",
  timed_out: "GitHub did not answer in time",
  failed: "gh could not read them",
  rate_limited: "the GitHub API rate limit is spent until it resets",
});

function pullRequestsOf(run) {
  return Array.isArray(run?.pullRequests)
    ? run.pullRequests.filter((entry) => Number.isSafeInteger(entry?.number) && typeof entry.url === "string")
    : [];
}

function stateOf(entry) {
  return ["opened", "closed", "reopened", "merged"].includes(entry.state)
    ? entry.state : Number.isSafeInteger(entry.mergedAtMs) ? "merged" : "opened";
}

function checksOf(entry) {
  if (!["opened", "reopened"].includes(stateOf(entry))) return undefined;
  const { checks } = entry;
  return ["failed", "passed", "running"].includes(checks?.state) &&
    typeof checks.headCommit === "string" && /^[a-f0-9]{40}(?:[a-f0-9]{24})?$/i.test(checks.headCommit) &&
    Number.isSafeInteger(checks.atMs) ? checks : undefined;
}

/** The Run's newest pull request as one listing cell, such as "#12 merged". */
export function pullRequestCell(run) {
  const pullRequests = pullRequestsOf(run);
  const newest = pullRequests.at(-1);
  if (!newest) return "-";
  const more = pullRequests.length > 1 ? ` +${pullRequests.length - 1}` : "";
  const checks = checksOf(newest);
  return `#${newest.number} ${stateOf(newest)}${checks ? `, checks ${checks.state}` : ""}${more}`;
}

/** One line per pull request of the Run, for `dure runs show`. */
export function pullRequestLines(run, nowMs) {
  return pullRequestsOf(run).map((entry) => {
    const facts = [
      ["merged", entry.mergedAtMs],
      ["reopened", entry.reopenedAtMs],
      ["closed", entry.closedAtMs],
      ["opened", entry.openedAtMs],
    ].filter(([, at]) => Number.isSafeInteger(at))
      .sort(([, left], [, right]) => right - left)
      .map(([fact, at]) => `${fact} ${ageAgo(nowMs - at)}`);
    const source = entry.source === "claim" ? " from a claimed branch" : "";
    const line = `Pull request #${entry.number}: ${facts.join(", ") || "observed"} (${entry.url})${source}`;
    const checks = checksOf(entry);
    if (!checks) return line;
    const link = checks.state === "failed" ? ` (${entry.url}/checks)` : "";
    return `${line}, checks ${checks.state} on ${checks.headCommit.slice(0, 7)} ${ageAgo(nowMs - checks.atMs)}${link}`;
  });
}

/** One line per repository whose pull requests are not observed now. */
export function pullRequestObservationLines(notices, nowMs) {
  if (!Array.isArray(notices)) return [];
  return notices.flatMap((notice) => {
    if (typeof notice?.repository !== "string") return [];
    const repository = repositoryDisplay(notice.repository);
    const why = UNOBSERVED[notice.reason] ?? "gh could not read them";
    const since = Number.isSafeInteger(notice.sinceMs) ? ` (since ${ageAgo(nowMs - notice.sinceMs)})` : "";
    return [`Pull requests in ${repository} are not observed: ${why}${since}.`];
  });
}

/** What `dure runs --help` says about following. */
export const FOLLOW_PR_HELP = `Follow-pr shows the agent's branch and open pull requests. It is off by default.
On a Run's branch or one claimed by an agent in a terminal, turn it on to report failed checks and
reviews by people who can push to the repository. Dure skips reviews by the
pull request author and the GitHub account Dure uses. It includes failures
and requests for changes that still stand. Use show to check other reviews
yourself. Bot reviews appear there and never wake the agent.
Messages wait for the next turn and wake a resting agent.
Off or the end of the watch cancels waiting messages.
Show says what was sent, what waits and when a person is needed (run.followChecks
in --json). The message grants no permissions.`;

export const FOLLOW_CHECKS = "agent_runtime.follow_checks.v1";
const NO_BRANCH = "agent_follow_checks_no_branch";

export function supportsReviews(backend) {
  return backend.profile.expected?.capabilities?.includes("agent_runtime.follow_reviews.v1") === true;
}

export async function requestFollowChecks({ backend, requestBackend, agentId, choice }) {
  const error = backendCapabilityUnsupported(backend, FOLLOW_CHECKS, "tell an agent about failed checks");
  if (error) return { error };
  let result;
  try {
    ({ result } = await requestBackend(backend.profile, {
      requestId: randomUUID(), requiredCapabilities: [FOLLOW_CHECKS],
      operation: `agent_runtime.follow_checks.${choice ? "set" : "get"}`,
      body: { schemaVersion: 1, agentId, ...(choice ? { followChecks: choice === "on" } : {}) },
    }, backend.transportOptions));
  } catch (refusal) {
    if (backendRefusalCode(refusal) !== NO_BRANCH) throw refusal;
    if (choice === "on") {
      // Only the status response names a newer claimant. Keep the original
      // refusal if the backend cannot answer this read.
      const status = await requestFollowChecks({ backend, requestBackend, agentId }).catch(() => null);
      if (status?.canFollow === false && status.claimedBy) {
        return { error: { code: NO_BRANCH, message: status.claimedBy + " now claims the branch." } };
      }
    }
    return { error: { code: NO_BRANCH, message: "This agent has no branch of its own to follow. " +
      "An agent in a terminal can use dure claim to name its working branch." } };
  }
  if (result?.schemaVersion !== 1 || result.agentId !== agentId || typeof result.followChecks !== "boolean" ||
      (choice && result.followChecks !== (choice === "on"))) {
    return { error: { code: "runs_response_invalid", message: "The backend did not confirm the follow-checks setting." } };
  }
  const reviewsSupported = supportsReviews(backend);
  return { followChecks: result.followChecks, reviewsSupported,
    ...(typeof result.canFollow === "boolean" && { canFollow: result.canFollow }),
    ...(typeof result.claimedBy === "string" && { claimedBy: result.claimedBy }) };
}

export function formatFollowChecks({ run, followChecks, reviewsSupported, canFollow, claimedBy }, name) {
  const open = pullRequestsOf(run).filter((pr) => ["opened", "reopened"].includes(stateOf(pr)));
  const links = open.map((pr) => `#${pr.number} (${pr.url})`).join(", ");
  const branch = run?.followChecks?.branch;
  const where = branch && branch !== "(detached)" ? `branch ${branch}` : "no branch of its own";
  const what = reviewsSupported ? "checks and reviews" : "checks";
  const limit = reviewsSupported ? "" : ". This backend follows checks only.";
  const state = canFollow === false
    ? "but no branch right now" + (claimedBy ? " (" + claimedBy + " now claims the branch)" : "")
    : where;
  return `${name}: follow ${what} ${followChecks ? "on" : "off"}, ${state}, ${links || "no open pull request"}${limit}`;
}

const DELIVERY = Object.freeze({
  told: "agent told",
  waiting: "will tell the agent at its next turn",
  queued: "waiting for the agent",
  waiting_agent: "waiting for the agent",
  unknown: "waiting for GitHub's answer",
  retry: "will try again after a delivery failure",
  unavailable: "agent unavailable, a person is needed",
  uncertain: "delivery uncertain, a person is needed",
  withdrawn: "not sent, the commit or its checks changed",
  cancelled: "cancelled by a person",
});

export function followChecksLine({ followChecks }, reviewsSupported) {
  if (followChecks?.enabled !== true) return [];
  const last = followChecks.lastFailure;
  const known = Number.isSafeInteger(last?.number) && typeof last.headCommit === "string" && Object.hasOwn(DELIVERY, last.state);
  const label = reviewsSupported ? "Follow checks and reviews on" : "Follow checks on";
  const lines = [known ? `${label}, #${last.number} on ${last.headCommit.slice(0, 7)}, ${DELIVERY[last.state]}` : label];
  const review = followChecks.lastReview;
  if (Number.isSafeInteger(review?.number) && Object.hasOwn(DELIVERY, review.state)) {
    const words = review.state === "withdrawn" ? "no longer waiting" : DELIVERY[review.state];
    lines.push(`Review on #${review.number}, ${words}`);
  }
  for (const link of followChecks.outsideReviews ?? []) {
    lines.push(`Review without confirmed push access, for a person to check: ${link}`);
  }
  for (const link of followChecks.botReviews ?? []) {
    lines.push(`Bot review, for a person to check: ${link}`);
  }
  return lines;
}
