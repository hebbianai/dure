#!/usr/bin/env node
// Adds a pull request to its base branch's merge queue and waits until the queue
// merges it or gives it back (#1598). The queue checks the pull request on top
// of the latest main and of the entries ahead of it, so a branch that is merely
// behind main needs no update first.
//
// Safe to run again after an interruption: a pull request that is already in
// the queue keeps its place and is only waited for. It prints one final line;
// see EXIT_CODES for what each exit code means.
import { setTimeout as delay } from "node:timers/promises";
import { gitHubApi, gitHubGraphql } from "./lib/github-api.mjs";
import { RELEASE_REPOSITORY } from "./lib/public-release-contract.mjs";

export const POLL_MS = 60_000;
// The wait ends after this many reads in a row that failed or showed the pull
// request open but not queued. A queued pull request keeps its place while
// GitHub is unreachable, so only a long outage ends it.
export const MAX_UNSEEN_READS = 30;
const EXIT_CODES = Object.freeze({
  merged: 0,
  // Refused, removed from the queue or closed. Fix the reason, then run this again.
  "not merged": 1,
  // Wrong arguments, or the state could not be read. The pull request may be
  // queued; running this again tells.
  unknown: 2,
  // The base branch has no merge queue, and nothing was changed.
  "no merge queue": 3,
});

const PULL_REQUEST = `query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      id state headRefOid isMergeQueueEnabled
      mergeCommit { oid }
      mergeQueueEntry { state position }
      timelineItems(last: 1, itemTypes: [REMOVED_FROM_MERGE_QUEUE_EVENT]) {
        nodes { ... on RemovedFromMergeQueueEvent { id reason beforeCommit { oid } } }
      }
    }
  }
}`;
// The expected head refuses a pull request that was pushed to since it was read.
const ENQUEUE = `mutation($id: ID!, $head: GitObjectID!) {
  enqueuePullRequest(input: { pullRequestId: $id, expectedHeadOid: $head }) { mergeQueueEntry { position } }
}`;

const messageOf = (error) => (error instanceof Error ? error.message : String(error));
const lastRemoval = (pull) => pull.timelineItems.nodes.at(-1) ?? null;

/** How a pull request that left the open state ended, or null while it is open. */
function ended(pull) {
  if (pull.state === "MERGED") return { outcome: "merged", detail: pull.mergeCommit?.oid };
  if (pull.state === "CLOSED") return { outcome: "not merged", detail: "the pull request was closed" };
  return null;
}

/**
 * Enqueues the pull request `read()` returns, unless it is queued already, and
 * resolves with the outcome (a key of EXIT_CODES) and its detail.
 * `describeRemoval(removal)` says why the queue gave the pull request back.
 */
export async function mergeThroughQueue({ read, enqueue, describeRemoval, sleep = delay, log = console.log }) {
  const first = read();
  const before = ended(first);
  if (before) return before;
  if (!first.isMergeQueueEnabled) return { outcome: "no merge queue", detail: "the base branch takes merges directly" };
  if (!first.mergeQueueEntry) {
    try {
      enqueue(first);
    } catch (error) {
      // The answer can be lost after GitHub queued it, or someone queued it first,
      // so it counts as refused only if it is still open and not queued.
      const now = read();
      if (!ended(now) && !now.mergeQueueEntry) {
        return { outcome: "not merged", detail: `it could not be added to the merge queue: ${messageOf(error)}` };
      }
    }
  }
  let knownRemoval = lastRemoval(first)?.id;
  let shown = null;
  let problem = null;
  for (let unseen = 0; unseen < MAX_UNSEEN_READS; ) {
    await sleep(POLL_MS);
    unseen += 1;
    let pull;
    try {
      pull = read();
    } catch (error) {
      problem = messageOf(error);
      log(`Could not read the pull request: ${problem}`);
      continue;
    }
    const end = ended(pull);
    if (end) return end;
    const removal = lastRemoval(pull);
    const entry = pull.mergeQueueEntry;
    if (entry) {
      unseen = 0;
      // Someone may have put it back after a removal this loop never saw.
      knownRemoval = removal?.id;
      const status = `In the merge queue at position ${entry.position}: ${entry.state.toLowerCase().replaceAll("_", " ")}`;
      if (status !== shown) log(status);
      shown = status;
    } else if (removal && removal.id !== knownRemoval && removal.reason !== "merged") {
      return { outcome: "not merged", detail: `the merge queue removed it: ${describeRemoval(removal)}` };
    } else {
      // GitHub has not shown the new entry, or the merge, yet.
      problem = "the pull request is open, but neither queued nor removed from the queue";
    }
  }
  return { outcome: "unknown", detail: problem };
}

/**
 * Why the queue removed an entry, with the failed runs of the checks it waits
 * for. Other workflows also run on the entry's commit, and one of those can be
 * cancelled without saying anything about the entry (merge-queue-cleanup.yml).
 */
export function removalReason(api, repository, { reason, beforeCommit }) {
  const why = (reason ?? "no reason given").replaceAll("_", " ");
  if (!beforeCommit) return why;
  try {
    const failed = api(
      `repos/${repository}/actions/workflows/public-repository.yml/runs?event=merge_group&head_sha=${beforeCommit.oid}`,
    ).workflow_runs
      .filter((run) => run.status === "completed" && !["success", "skipped", "neutral"].includes(run.conclusion))
      .map((run) => run.html_url);
    return [why, ...failed].join(" ");
  } catch {
    // The link is a convenience; the reason stands without it.
    return why;
  }
}

async function main([number, ...rest]) {
  if (!/^[1-9]\d*$/.test(number ?? "") || rest.length > 0) {
    throw new Error("Usage: node scripts/enqueue-pull-request.mjs <pull request number>");
  }
  const [owner, name] = RELEASE_REPOSITORY.split("/");
  const { outcome, detail } = await mergeThroughQueue({
    read: () => {
      const pull = gitHubGraphql(PULL_REQUEST, { owner, name, number: Number(number) }).repository?.pullRequest;
      if (!pull) throw new Error(`pull request #${number} is unreadable`);
      return pull;
    },
    enqueue: ({ id, headRefOid }) => gitHubGraphql(ENQUEUE, { id, head: headRefOid }),
    describeRemoval: (removal) => removalReason(gitHubApi, RELEASE_REPOSITORY, removal),
  });
  console.log(`${outcome}: ${detail}`);
  process.exitCode = EXIT_CODES[outcome];
}

if (import.meta.main) {
  try {
    await main(process.argv.slice(2));
  } catch (error) {
    console.error(messageOf(error));
    process.exitCode = EXIT_CODES.unknown;
  }
}
