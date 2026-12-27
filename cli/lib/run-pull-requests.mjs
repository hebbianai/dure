// The pull requests the backend observed for each Run, as `dure runs` prints
// them. Older backends omit checks and may report only opening and merge times.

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
    const line = `Pull request #${entry.number}: ${facts.join(", ") || "observed"} (${entry.url})`;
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
