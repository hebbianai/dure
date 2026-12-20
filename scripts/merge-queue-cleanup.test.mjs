import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { cancelReplacedRuns } from "./merge-queue-cleanup.mjs";

const repository = "hebbianai/dure";
const sha = (character) => character.repeat(40);
// This cleanup's own entry, and the main commit it was put on top of.
const own = sha("a");
const main = sha("0");
const branch = (number, base) => `gh-readonly-queue/main/pr-${number}-${base}`;
const run = (id, head, overrides = {}) => ({
  id,
  head_sha: head,
  head_branch: branch(id, main),
  status: "in_progress",
  html_url: `https://github.com/${repository}/actions/runs/${id}`,
  ...overrides,
});

const RUNS = `repos/${repository}/actions/workflows/public-repository.yml/runs?event=merge_group&per_page=100`;
const BRANCHES = `repos/${repository}/git/matching-refs/heads/gh-readonly-queue/main/?per_page=100`;

// GitHub as the cleanup reads it: the queue runs, the commits that have a queue
// branch now, how a commit compares with main (an Error when that is
// unreadable), and what a run that could not be cancelled reads as afterwards.
function cleanup({ runs, entries, compared: comparisons = {}, refused = {} }) {
  const reads = [];
  const cancelled = [];
  const api = (route) => {
    reads.push(route);
    if (route === RUNS) return runs === null ? {} : { workflow_runs: runs };
    if (route === BRANCHES) {
      return entries === null ? {} : entries.map((head) => ({ ref: `refs/heads/${branch(1, main)}`, object: { sha: head } }));
    }
    const compared = route.match(/\/compare\/([0-9a-f]{40})\.\.\.main$/)?.[1];
    if (compared) {
      const status = comparisons[compared] ?? "diverged";
      if (status instanceof Error) throw status;
      return { status };
    }
    const read = route.match(/\/actions\/runs\/(\d+)$/)?.[1];
    if (read) return { status: refused[read] ?? "in_progress" };
    throw new Error(`unexpected route ${route}`);
  };
  const cancel = (id) => {
    if (refused[id]) throw new Error("HTTP 409");
    cancelled.push(id);
  };
  return { ...cancelReplacedRuns({ api, cancel, repository, entry: own }), cancelled, reads };
}

describe("merge queue cleanup", () => {
  it("cancels the unfinished runs of entries that no longer have a queue branch", () => {
    const { cancelled, failures, summary } = cleanup({
      runs: [
        run(5, own),
        run(4, sha("b"), { status: "queued" }),
        run(3, sha("c"), { status: "queued" }),
        run(2, sha("d")),
        run(1, sha("e"), { status: "completed" }),
      ],
      entries: [own, sha("b")],
    });
    expect(cancelled).toEqual([3, 2]);
    expect(failures).toBe(0);
    expect(summary).toContain("actions/runs/3");
    expect(summary).not.toContain("actions/runs/4");
  });

  it("cancels nothing while every unfinished run belongs to a current entry", () => {
    const { cancelled, summary } = cleanup({ runs: [run(2, own), run(1, sha("b"))], entries: [sha("b"), own] });
    expect(cancelled).toEqual([]);
    expect(summary).toContain("No replaced run");
  });

  it("leaves everything alone when its own entry has no branch", () => {
    // Its entry was replaced, and the entry that replaced it cleans up; or the
    // listing is stale, and a run missing from it proves nothing.
    for (const entries of [[], [sha("b")]]) {
      const { cancelled, summary } = cleanup({ runs: [run(2, own), run(1, sha("c"))], entries });
      expect(cancelled).toEqual([]);
      expect(summary).toContain("no longer in the queue");
    }
  });

  it.each(["identical", "ahead"])("keeps the run of a commit that landed, which is main's evidence (main is %s)", (status) => {
    const { cancelled, failures } = cleanup({
      runs: [run(2, own), run(1, sha("c"))],
      entries: [own],
      compared: { [sha("c")]: status },
    });
    expect(cancelled).toEqual([]);
    expect(failures).toBe(0);
  });

  it("cancels nothing when it cannot tell whether the commit landed", () => {
    const { cancelled, failures, summary } = cleanup({
      runs: [run(2, own), run(1, sha("c"))],
      entries: [own],
      compared: { [sha("c")]: new Error("HTTP 502") },
    });
    expect(cancelled).toEqual([]);
    expect(failures).toBe(1);
    expect(summary).toMatch(/runs\/1.*HTTP 502/);
  });

  it("lists the runs before the branches, so a new entry's run is never taken for a replaced one", () => {
    const { reads } = cleanup({ runs: [run(2, own)], entries: [own] });
    expect(reads).toEqual([RUNS, BRANCHES]);
  });

  it("ignores runs that are not on one of the branches of main's queue", () => {
    const { cancelled } = cleanup({
      runs: [run(2, own), run(1, sha("c"), { head_branch: `gh-readonly-queue/next/pr-1-${main}` }), run(3, sha("d"), { head_branch: null })],
      entries: [own],
    });
    expect(cancelled).toEqual([]);
  });

  it("reports a run it could not cancel, unless that run finished meanwhile", () => {
    const { cancelled, failures, summary } = cleanup({
      runs: [run(4, own), run(3, sha("c")), run(2, sha("d")), run(1, sha("e"))],
      entries: [own],
      refused: { 3: "completed", 2: "in_progress" },
    });
    // One failure does not stop the others.
    expect(cancelled).toEqual([1]);
    expect(failures).toBe(1);
    expect(summary).toMatch(/runs\/3.*finished/);
    expect(summary).toMatch(/runs\/2.*HTTP 409/);
  });

  it("cancels nothing when GitHub's answer is incomplete", () => {
    expect(() => cleanup({ runs: null, entries: [own] })).toThrow(/incomplete/);
    expect(() => cleanup({ runs: [run(1, sha("c"))], entries: null })).toThrow(/incomplete/);
  });

  // The command with a fake `gh` that knows `answers`; `gh run cancel` exits with
  // `cancelStatus`.
  function command(answers, cancelStatus = 0) {
    const directory = mkdtempSync(join(tmpdir(), "dure-queue-cleanup-"));
    writeFileSync(
      join(directory, "gh"),
      `#!${process.execPath}\nconst fs = require("node:fs"), args = process.argv.slice(2);\n` +
        `fs.appendFileSync(${JSON.stringify(join(directory, "calls"))}, args.join(" ") + "\\n");\n` +
        `if (args[0] !== "api") process.exit(${cancelStatus});\n` +
        `const answer = ${JSON.stringify(answers)}[args[1]];\n` +
        `if (answer === undefined) process.exit(1);\nconsole.log(JSON.stringify(answer));\n`,
      { mode: 0o755 },
    );
    const summary = join(directory, "summary");
    const result = spawnSync(process.execPath, [fileURLToPath(new URL("./merge-queue-cleanup.mjs", import.meta.url))], {
      env: {
        ...withoutLocalGitOverrides(),
        PATH: `${directory}:${process.env.PATH}`,
        GITHUB_REPOSITORY: repository,
        GITHUB_SHA: own,
        GITHUB_STEP_SUMMARY: summary,
      },
      encoding: "utf8",
    });
    const calls = readFileSync(join(directory, "calls"), "utf8").trim().split("\n");
    return { result, calls, summary: existsSync(summary) ? readFileSync(summary, "utf8") : "" };
  }

  it("runs as a command, writes the step summary, and fails when a run or an answer did", () => {
    const answers = {
      [RUNS]: { workflow_runs: [run(2, own), run(1, sha("c"))] },
      [BRANCHES]: [{ object: { sha: own } }],
      [`repos/${repository}/compare/${sha("c")}...main`]: { status: "diverged" },
    };
    const cancelled = command(answers);
    expect(cancelled.result.status, cancelled.result.stderr).toBe(0);
    expect(cancelled.calls.at(-1)).toBe(`run cancel 1 --repo ${repository}`);
    expect(cancelled.summary).toContain("actions/runs/1");

    const refused = command({ ...answers, [`repos/${repository}/actions/runs/1`]: { status: "in_progress" } }, 1);
    expect(refused.result.status).toBe(1);
    expect(refused.summary).toContain("Could not cancel");

    const unreadable = command({});
    expect(unreadable.result.status).toBe(1);
    expect(unreadable.calls).toHaveLength(1);
  });
});

describe("merge queue cleanup workflow", () => {
  const workflow = parse(
    readFileSync(resolve(fileURLToPath(new URL("..", import.meta.url)), ".github/workflows/merge-queue-cleanup.yml"), "utf8"),
  );

  it("runs for every queue entry and never holds up the queue", () => {
    // Without filters: it runs for every entry of this repository's queue.
    expect(workflow.on).toEqual({ merge_group: null });
    expect(Object.values(workflow.jobs).map((job) => job.if)).toEqual(["github.repository == 'hebbianai/dure'"]);
    // The newest entry's run always starts, and it sees every replaced run.
    expect(workflow.concurrency).toEqual({ group: "merge-queue-cleanup", "cancel-in-progress": false });
  });

  it("may write to actions and read the repository, nothing else", () => {
    expect(workflow.permissions).toEqual({ contents: "read" });
    const jobs = Object.values(workflow.jobs);
    expect(jobs).toHaveLength(1);
    expect(jobs[0].permissions).toEqual({ actions: "write", contents: "read" });
    expect(jobs[0]["runs-on"]).toBe("ubuntu-24.04");
    const commands = jobs[0].steps.filter((step) => step.run);
    expect(commands.map((step) => [step.run, step.if])).toEqual([
      ["node scripts/merge-queue-cleanup.mjs", undefined],
      // A run that could not be cancelled does not keep the caches from being trimmed.
      ["node scripts/public-ci.mjs trim-caches", "${{ !cancelled() }}"],
    ]);
    for (const step of commands) expect(step.env).toEqual({ GH_TOKEN: "${{ github.token }}" });
    expect(jobs[0].steps.slice(-2)).toEqual(commands);
    expect(jobs[0].steps[0].with).toMatchObject({ "persist-credentials": false, "sparse-checkout": "scripts" });
  });
});
