// The pull requests the backend observed for each Run, as `dure runs` prints
// them. Current backends fold `pr.opened`, `pr.closed`, `pr.reopened` and
// `pr.merged` into `state` (`open`, `closed`, `merged`); older backends omit
// `state` and report only `openedAtMs` and `mergedAtMs`.

import { ageAgo, repositoryDisplay } from "./phrases.mjs";

const STATES = new Set(["open", "closed", "merged"]);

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

function pullRequestStateLabel(entry) {
  if (STATES.has(entry.state)) return entry.state;
  return Number.isSafeInteger(entry.mergedAtMs) ? "merged" : "opened";
}

/** The Run's newest pull request as one listing cell, such as "#12 merged". */
export function pullRequestCell(run) {
  const pullRequests = pullRequestsOf(run);
  const newest = pullRequests.at(-1);
  if (!newest) return "-";
  const more = pullRequests.length > 1 ? ` +${pullRequests.length - 1}` : "";
  return `#${newest.number} ${pullRequestStateLabel(newest)}${more}`;
}

/** One line per pull request of the Run, for `dure runs show`. */
export function pullRequestLines(run, nowMs) {
  return pullRequestsOf(run).map((entry) => {
    const facts = [
      ["merged", entry.mergedAtMs],
      ["reopened", entry.reopenedAtMs],
      ["closed", entry.closedAtMs],
      ["opened", entry.openedAtMs],
    ].filter(([, at]) => Number.isSafeInteger(at)).map(([fact, at]) => `${fact} ${ageAgo(nowMs - at)}`);
    return `Pull request #${entry.number}: ${facts.join(", ") || "observed"} (${entry.url})`;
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
