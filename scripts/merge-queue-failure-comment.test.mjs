import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { mergeQueueEntryBase, mergeQueueEntryPullRequest, REPLACED_ENTRY_STEP } from "./lib/main-merge-queue.mjs";
import { commentOnRemovals, LOOK_MS, LOOKS, removalComment } from "./merge-queue-failure-comment.mjs";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const repository = "hebbianai/dure";
const BASE = "b".repeat(40);
const run = {
  id: 77,
  event: "merge_group",
  head_branch: `gh-readonly-queue/main/pr-1868-${BASE}`,
  head_sha: "e".repeat(40),
  html_url: "https://github.com/hebbianai/dure/actions/runs/77",
  created_at: "2026-12-14T04:22:37Z",
  updated_at: "2026-12-14T04:58:02Z",
};
const job = (name, conclusion) => ({ name, conclusion, html_url: `https://github.com/job/${encodeURIComponent(name)}` });
const jobs = [job("Plan", "success"), job("Hmux checks", "failure"), job("Desktop checks", "skipped"), job("Public repository checks", "failure")];

describe("the branch of a merge queue entry", () => {
  it("names its pull request and the commit it was put on top of", () => {
    expect(mergeQueueEntryPullRequest(run.head_branch)).toBe(1868);
    expect(mergeQueueEntryBase(run.head_branch)).toBe(BASE);
    for (const branch of ["main", "gh-readonly-queue/main/pr-x-abc", `gh-readonly-queue/other/pr-7-${BASE}`, undefined]) {
      expect(mergeQueueEntryPullRequest(branch), String(branch)).toBeNull();
    }
  });
});

describe("the comment", () => {
  it("names each failed job with its log, and the run", () => {
    const body = removalComment({ run, jobs, reason: "failed_checks" });
    expect(body.split("\n")[0]).toBe("<!-- merge-queue-run 77 -->");
    expect(body).toContain(`The merge queue gave this pull request back (failed checks): its [checks](${run.html_url})`);
    expect(body).toContain("- `Hmux checks`: failure ([log](https://github.com/job/Hmux%20checks))");
    expect(body).toContain("- `Public repository checks`: failure");
    expect(body).not.toContain("Plan");
    expect(body).not.toContain("Desktop checks");
    expect(body).toContain("a maintainer then queues it again");
  });

  it("shows a job's name only as code, whatever the entry's workflow calls it", () => {
    const body = removalComment({ run, jobs: [job("x` [click](https://evil.invalid) @someone\nmore", "failure")], reason: null });
    expect(body).toContain("- `x [click](https://evil.invalid) @someonemore`: failure");
    expect(body).toContain("The merge queue gave this pull request back: its [checks]");
    expect(removalComment({ run, jobs: [job("Plan", "success")] })).toContain("No job of the run reports a failure");
  });

  it("leaves out the jobs that were only cancelled because another one failed", () => {
    const stopped = [job("App core checks (lints)", "failure"), job("Desktop checks", "cancelled"), job("Public repository checks", "failure")];
    const body = removalComment({ run, jobs: stopped, reason: "failed_checks" });
    expect(body).toContain("- `App core checks (lints)`: failure");
    expect(body).toContain("- `Public repository checks`: failure");
    expect(body).not.toContain("Desktop checks");
    // Without a failure of its own, a run shows everything that did not pass.
    expect(removalComment({ run, jobs: stopped.slice(1), reason: "failed_checks" })).toContain("- `Desktop checks`: cancelled");
  });
});

describe("commenting on the pull requests the queue gave back", () => {
  const entry = (number, changes = {}) => ({
    ...run,
    id: number,
    head_branch: `gh-readonly-queue/main/pr-${number}-${BASE}`,
    head_sha: String(number).padStart(40, "0"),
    conclusion: "failure",
    ...changes,
  });
  const inQueue = (oid) => ({ state: "OPEN", mergeQueueEntry: { headCommit: { oid } }, timelineItems: { nodes: [] } });
  const AFTER = "2026-12-14T04:58:16Z";
  const removed = (oid, reason = "failed_checks", createdAt = AFTER) => ({
    state: "OPEN",
    mergeQueueEntry: null,
    timelineItems: { nodes: [{ id: "r1", reason, createdAt, beforeCommit: oid && { oid } }] },
  });
  // A GitHub whose pull requests answer each look with the next of their states.
  function fakeGitHub({ runs, states, jobsOf = {}, comments = {} }) {
    const calls = [];
    const looks = {};
    const slept = [];
    const api = (route) => {
      if (route.includes("/workflows/")) {
        expect(route).toBe(`repos/${repository}/actions/workflows/public-repository.yml/runs?event=merge_group&status=completed&per_page=50`);
        return { workflow_runs: runs };
      }
      const [, id] = /\/runs\/(\d+)\/jobs\?/.exec(route) ?? [];
      if (id) return { total_count: (jobsOf[id] ?? jobs).length, jobs: jobsOf[id] ?? jobs };
      const [, number] = /\/issues\/(\d+)\/comments\?/.exec(route) ?? [];
      if (!number) throw new Error(`unexpected route ${route}`);
      expect(route).toContain(`since=${run.created_at}`);
      const page = Number(/[?&]page=(\d+)/.exec(route)[1]);
      return (comments[number] ?? []).slice((page - 1) * 100, page * 100);
    };
    const graphql = (query, { number, ...repo }) => {
      expect(repo).toEqual({ owner: "hebbianai", name: "dure" });
      looks[number] = (looks[number] ?? 0) + 1;
      const state = states[number][Math.min(looks[number], states[number].length) - 1];
      if (state instanceof Error) throw state;
      return { repository: { pullRequest: state } };
    };
    const start = () =>
      commentOnRemovals({ api, graphql, gh: (args) => calls.push(args), repository, sleep: async (ms) => slept.push(ms) });
    return { calls, looks, slept, start };
  }
  const only = (state, changes, more = {}) => {
    const stopped = entry(1868, changes);
    return fakeGitHub({ runs: [stopped], states: { 1868: [].concat(state) }, ...more });
  };
  const ENTRY = entry(1868).head_sha;

  it("comments once the queue has recorded the removal for a run's commit", async () => {
    const github = only([inQueue(ENTRY), inQueue(ENTRY), removed(ENTRY)]);
    expect(await github.start()).toEqual(["Said on #1868 why the merge queue gave it back."]);
    expect(github.slept).toEqual([LOOK_MS, LOOK_MS]);
    expect(github.calls).toHaveLength(1);
    const [args] = github.calls;
    expect(args.slice(0, 4)).toEqual(["api", "--method", "POST", `repos/${repository}/issues/1868/comments`]);
    expect(args[4]).toBe("-f");
    expect(args[5]).toMatch(/^body=<!-- merge-queue-run 1868 -->\nThe merge queue gave this pull request back \(failed checks\)/);
  });

  it("finds a removal that came long after its run, once the entry ahead is done", async () => {
    // The first time, the failed entry still stands behind another one.
    const early = only(inQueue(ENTRY));
    expect(await early.start()).toEqual([]);
    expect(early.looks[1868]).toBe(LOOKS);
    expect(early.calls).toEqual([]);
    // The run of the entry ahead ends, and GitHub takes both out: one merged, one given back.
    const later = fakeGitHub({
      runs: [entry(1870, { conclusion: "success" }), entry(1868)],
      states: { 1868: [inQueue(ENTRY), removed(ENTRY)] },
    });
    expect(await later.start()).toEqual(["Said on #1868 why the merge queue gave it back."]);
    expect(later.looks).toEqual({ 1868: 2 });
  });

  it("looks again while nothing says what came of the entry", async () => {
    for (const unclear of [
      // Gone from the queue, and the removal is not recorded yet.
      { state: "OPEN", mergeQueueEntry: null, timelineItems: { nodes: [] } },
      // The last removal is older than the run.
      removed("c".repeat(40), "failed_checks", "2026-12-14T03:00:00Z"),
      // GitHub names no commit for the entry.
      { ...inQueue(ENTRY), mergeQueueEntry: { headCommit: null } },
    ]) {
      const github = only([unclear, removed(ENTRY)]);
      expect(await github.start()).toEqual(["Said on #1868 why the merge queue gave it back."]);
      expect(github.looks[1868]).toBe(2);
    }
  });

  it("looks only at stopped runs of the queue's entries", async () => {
    const github = fakeGitHub({
      runs: [entry(5, { conclusion: "success" }), entry(6, { head_branch: "main" }), entry(7, { head_branch: "agent/some-change" })],
      states: {},
    });
    expect(await github.start()).toEqual([]);
    expect(github.looks).toEqual({});
  });

  it("says nothing for an entry that was replaced, or a pull request the queue did not give back", async () => {
    const other = "c".repeat(40);
    for (const [state, outcome] of [
      [inQueue(other), "#1868 is in the queue again."],
      [{ ...removed(ENTRY), mergeQueueEntry: { headCommit: { oid: other } } }, "#1868 is in the queue again."],
      [{ ...removed(ENTRY), state: "MERGED" }, "#1868 is merged."],
      [removed(other), "The merge queue did not take #1868 out for run 1868."],
      // A removal for a conflict names no commit.
      [removed(null, "merge_conflict"), "The merge queue did not take #1868 out for run 1868."],
      // A maintainer's removal carries the entry's commit too.
      [removed(ENTRY, "manual"), "The merge queue did not take #1868 out for run 1868."],
    ]) {
      const github = only(state);
      expect(await github.start()).toEqual([outcome]);
      expect(github.looks[1868], outcome).toBe(1);
      expect(github.calls, outcome).toEqual([]);
    }
  });

  it("comments on a cancelled run only when one of its jobs had failed", async () => {
    const required = job("Public repository checks", "failure");
    const cancelled = { conclusion: "cancelled" };
    const stopped = only(removed(ENTRY), cancelled, {
      jobsOf: { 1868: [job("App core checks (lints)", "failure"), job("Desktop checks", "cancelled"), required] },
    });
    expect(await stopped.start()).toEqual(["Said on #1868 why the merge queue gave it back."]);
    // The cleanup of replaced entries cancels runs too. The required result fails in each of them.
    const replaced = only(removed(ENTRY), cancelled, { jobsOf: { 1868: [job("Desktop checks", "cancelled"), required] } });
    expect(await replaced.start()).toEqual(["Run 1868 was cancelled before one of its jobs failed."]);
    expect(replaced.calls).toEqual([]);
  });

  it("says nothing for a run that stopped because GitHub had already replaced or removed its entry", async () => {
    const required = job("Public repository checks", "failure");
    const plan = (step) => ({ ...job("Select public checks", "failure"), steps: [{ name: "Set up job", conclusion: "success" }, { name: step, conclusion: "failure" }] });
    const stopped = only(removed(ENTRY), {}, { jobsOf: { 1868: [plan(REPLACED_ENTRY_STEP), required] } });
    expect(await stopped.start()).toEqual(["Run 1868 stopped because GitHub had already replaced or removed its entry."]);
    expect(stopped.calls).toEqual([]);
    // A plan job that failed at any other step failed for the change.
    const failed = only(removed(ENTRY), {}, { jobsOf: { 1868: [plan("Classify the complete change"), required] } });
    expect(await failed.start()).toEqual(["Said on #1868 why the merge queue gave it back."]);
  });

  it("comments only once per run, however often it looks", async () => {
    const bot = { login: "github-actions[bot]" };
    const having = (...comments) => only(removed(ENTRY), {}, { comments: { 1868: comments } });
    const again = having({ user: bot, body: "<!-- merge-queue-run 1868 -->\nThe merge queue gave …" });
    expect(await again.start()).toEqual(["#1868 has the comment for run 1868."]);
    expect(again.calls).toEqual([]);
    const other = having({ user: bot, body: "<!-- merge-queue-run 76 -->" }, { user: bot, body: null });
    await other.start();
    expect(other.calls).toHaveLength(1);
    // Also behind a hundred others.
    const busy = having(...Array.from({ length: 130 }, () => ({ user: { login: "someone" }, body: "…" })), { user: bot, body: "<!-- merge-queue-run 1868 -->" });
    expect(await busy.start()).toEqual(["#1868 has the comment for run 1868."]);
    // Anybody can write the marker; it counts only from the workflow.
    const forged = having({ user: { login: "someone" }, body: "<!-- merge-queue-run 1868 -->" });
    await forged.start();
    expect(forged.calls).toHaveLength(1);
  });

  it("goes on with the other runs when one can't be read", async () => {
    const github = fakeGitHub({
      runs: [entry(1), entry(2), entry(3)],
      states: { 1: [new Error("HTTP 502\nmore")], 2: [removed(entry(2).head_sha)], 3: [new Error("HTTP 502"), removed(entry(3).head_sha)] },
    });
    expect(await github.start()).toEqual([
      "Said on #2 why the merge queue gave it back.",
      "Said on #3 why the merge queue gave it back.",
      "::warning::Could not look at run 1: HTTP 502",
    ]);
  });
});

describe("the workflow", () => {
  const text = readFileSync(resolve(root, ".github/workflows/merge-queue-failure-comment.yml"), "utf8");
  const workflow = parse(text);
  const { comment } = workflow.jobs;

  it("looks after every merge queue run of the public checks in this repository", () => {
    const publicChecks = parse(readFileSync(resolve(root, ".github/workflows/public-repository.yml"), "utf8"));
    expect(workflow.on).toEqual({ workflow_run: { workflows: [publicChecks.name], types: ["completed"] } });
    const runs = (event, where = repository) =>
      runInNewContext(comment.if, { github: { repository: where, event: { workflow_run: { event } } } });
    // Also after a run that passed: that is when GitHub takes out the failed entries behind it.
    expect(runs("merge_group")).toBe(true);
    for (const event of ["pull_request", "push", "workflow_dispatch"]) expect(runs(event), event).toBe(false);
    expect(runs("merge_group", "someone/dure")).toBe(false);
    // Two at once could both comment on the same run. Each looks at all of them, so the newest may replace one that waits.
    expect(workflow.concurrency["cancel-in-progress"]).toBe(false);
    const group = (event, run_id) =>
      runInNewContext(/\$\{\{(.*)\}\}/.exec(workflow.concurrency.group)[1], { github: { run_id, event: { workflow_run: { event } } } });
    expect(group("merge_group", "7")).toBe(group("merge_group", "8"));
    // What follows a pull request's run does nothing, and must not replace one that waits.
    expect(group("pull_request", "9")).not.toBe(group("merge_group", "7"));
    expect(group("pull_request", "9")).not.toBe(group("pull_request", "10"));
    expect(comment["timeout-minutes"] * 60_000).toBeGreaterThan(LOOKS * LOOK_MS);
  });

  it("runs only the default branch's script, with no more rights than it needs", () => {
    expect(workflow.permissions).toEqual({ contents: "read" });
    expect(comment.permissions).toEqual({ actions: "read", contents: "read", "pull-requests": "write" });
    const [checkout, node, step] = comment.steps;
    expect(checkout.with).toEqual({
      ref: "${{ github.event.repository.default_branch }}",
      "persist-credentials": false,
      "sparse-checkout": "scripts",
    });
    expect(node.uses).toMatch(/^actions\/setup-node@[0-9a-f]{40}$/);
    expect(step.run).toBe("node scripts/merge-queue-failure-comment.mjs");
    expect(step.env).toEqual({ GH_TOKEN: "${{ github.token }}" });
    expect(text).not.toMatch(/workflow_run\.(?:head_branch|display_title|head_commit)/);
  });
});
