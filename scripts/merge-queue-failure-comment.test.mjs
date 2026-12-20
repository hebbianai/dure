import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { mergeQueueEntryBase, mergeQueueEntryPullRequest } from "./lib/main-merge-queue.mjs";
import { commentOnRemoval, LOOK_MS, LOOKS, removalComment } from "./merge-queue-failure-comment.mjs";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const repository = "hebbianai/dure";
const ENTRY = "e".repeat(40);
const BASE = "b".repeat(40);
const run = {
  id: 77,
  event: "merge_group",
  head_branch: `gh-readonly-queue/main/pr-1868-${BASE}`,
  head_sha: ENTRY,
  html_url: "https://github.com/hebbianai/dure/actions/runs/77",
  created_at: "2026-12-14T04:22:37Z",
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

describe("commenting on a pull request the queue gave back", () => {
  // A GitHub that removes the pull request for `removedFor` after `lateBy` looks.
  function fakeGitHub({
    removedFor = ENTRY,
    reason = "failed_checks",
    lateBy = 0,
    state = "OPEN",
    comments = [],
    event = "merge_group",
    conclusion = "failure",
    runJobs = jobs,
  } = {}) {
    const calls = [];
    let looks = 0;
    const api = (route) => {
      if (route === `repos/${repository}/actions/runs/77`) return { ...run, event, conclusion };
      if (route.startsWith(`repos/${repository}/actions/runs/77/jobs?`)) return { total_count: runJobs.length, jobs: runJobs };
      if (route.startsWith(`repos/${repository}/issues/1868/comments?`)) {
        expect(route).toContain(`since=${run.created_at}`);
        return comments;
      }
      throw new Error(`unexpected route ${route}`);
    };
    const graphql = (query, variables) => {
      expect(variables).toEqual({ owner: "hebbianai", name: "dure", number: 1868 });
      looks += 1;
      const nodes = looks > lateBy && removedFor ? [{ id: "r1", reason, beforeCommit: { oid: removedFor } }] : [];
      return { repository: { pullRequest: { state, timelineItems: { nodes } } } };
    };
    const gh = (args) => calls.push(args);
    const slept = [];
    const start = () =>
      commentOnRemoval({ api, graphql, gh, repository, runId: "77", sleep: async (ms) => slept.push(ms) });
    return { calls, slept, start, looks: () => looks };
  }

  it("comments once the queue has recorded the removal for this run's commit", async () => {
    const github = fakeGitHub({ lateBy: 2 });
    expect(await github.start()).toBe("Said on #1868 why the merge queue gave it back.");
    expect(github.slept).toEqual([LOOK_MS, LOOK_MS]);
    expect(github.calls).toHaveLength(1);
    const [args] = github.calls;
    expect(args.slice(0, 4)).toEqual(["api", "--method", "POST", `repos/${repository}/issues/1868/comments`]);
    expect(args[4]).toBe("-f");
    expect(args[5]).toMatch(/^body=<!-- merge-queue-run 77 -->\nThe merge queue gave this pull request back \(failed checks\)/);
  });

  it("says nothing for a run whose entry was replaced, or a pull request that is no longer open", async () => {
    const replaced = fakeGitHub({ removedFor: "c".repeat(40) });
    expect(await replaced.start()).toContain("did not take #1868 out");
    expect(replaced.looks()).toBe(LOOKS);
    expect(replaced.calls).toEqual([]);
    const merged = fakeGitHub({ state: "MERGED" });
    expect(await merged.start()).toBe("#1868 is merged.");
    expect(merged.calls).toEqual([]);
    // A maintainer's removal carries the entry's commit too.
    const manual = fakeGitHub({ reason: "manual" });
    expect(await manual.start()).toContain("did not take #1868 out");
    expect(manual.calls).toEqual([]);
    const push = fakeGitHub({ event: "push" });
    expect(await push.start()).toContain("no entry of main's merge queue");
    expect(push.looks()).toBe(0);
  });

  it("comments on a cancelled run only when one of its jobs had failed", async () => {
    const required = job("Public repository checks", "failure");
    const stopped = fakeGitHub({ conclusion: "cancelled", runJobs: [job("App core checks (lints)", "failure"), job("Desktop checks", "cancelled"), required] });
    expect(await stopped.start()).toBe("Said on #1868 why the merge queue gave it back.");
    expect(stopped.calls).toHaveLength(1);
    // The cleanup of replaced entries cancels runs too. The required result fails in each of them.
    const replaced = fakeGitHub({ conclusion: "cancelled", runJobs: [job("Desktop checks", "cancelled"), required] });
    expect(await replaced.start()).toContain("cancelled before one of its jobs failed");
    expect(replaced.looks()).toBe(0);
    expect(replaced.calls).toEqual([]);
  });

  it("comments only once per run, also when the job runs again", async () => {
    const bot = { login: "github-actions[bot]" };
    const again = fakeGitHub({ comments: [{ user: bot, body: "<!-- merge-queue-run 77 -->\nThe merge queue gave …" }] });
    expect(await again.start()).toContain("has the comment for run 77");
    expect(again.calls).toEqual([]);
    const other = fakeGitHub({ comments: [{ user: bot, body: "<!-- merge-queue-run 76 -->" }, { user: bot, body: null }] });
    await other.start();
    expect(other.calls).toHaveLength(1);
    // Anybody can write the marker; it counts only from the workflow.
    const forged = fakeGitHub({ comments: [{ user: { login: "someone" }, body: "<!-- merge-queue-run 77 -->" }] });
    await forged.start();
    expect(forged.calls).toHaveLength(1);
  });
});

describe("the workflow", () => {
  const text = readFileSync(resolve(root, ".github/workflows/merge-queue-failure-comment.yml"), "utf8");
  const workflow = parse(text);
  const { comment } = workflow.jobs;

  it("runs for every failed or cancelled merge queue run of the public checks in this repository", () => {
    const publicChecks = parse(readFileSync(resolve(root, ".github/workflows/public-repository.yml"), "utf8"));
    expect(workflow.on).toEqual({ workflow_run: { workflows: [publicChecks.name], types: ["completed"] } });
    const runs = (event, conclusion, where = repository) =>
      runInNewContext(comment.if, { github: { repository: where, event: { workflow_run: { event, conclusion } } } });
    for (const conclusion of ["failure", "cancelled"]) expect(runs("merge_group", conclusion), conclusion).toBe(true);
    for (const conclusion of ["success", "skipped"]) expect(runs("merge_group", conclusion), conclusion).toBe(false);
    for (const event of ["pull_request", "push", "workflow_dispatch"]) expect(runs(event, "failure"), event).toBe(false);
    expect(runs("merge_group", "failure", "someone/dure")).toBe(false);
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
    expect(step.env).toEqual({ GH_TOKEN: "${{ github.token }}", RUN_ID: "${{ github.event.workflow_run.id }}" });
    expect(text).not.toMatch(/workflow_run\.(?:head_branch|display_title|head_commit)/);
  });
});
